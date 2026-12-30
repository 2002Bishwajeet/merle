//! Sending from a server, where nobody waits in the app: a send is queued for the owner to approve on Merle's own
//! page, which the agent can neither see nor answer (docs/SECURITY-SERVER.md, AGENT-4).

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use engine::{AgentAccess, Connect};
use mail_service::approval;
use mail_store::{AgentSendState, AskedBy, PublicEndpoint, QueuedSend};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResponse, ElicitRequest, ElicitRequestParams, InputRequest, InputRequiredResult, ProtocolVersion,
    ServerRequest, Tool, ToolAnnotations,
};
use rmcp::service::{PeerRequestOptions, RequestContext};
use rmcp::{RoleServer, tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::timeout;

use super::{
    DraftArgs, MailServer, Reply, SEND_RECIPIENTS_MAX, Touched, agent, date, forget, pretty, refused_send,
    source, store_failed, touched,
};

/// The page's place on Merle's public address.
pub(crate) const PAGE: &str = "/approve";

const SEND_EMAIL: &str = "Queues an email for the user to approve, with body, format, html and attachments as \
    create_draft takes them, and returns its send id at once. Nothing is sent until they approve it on Merle's own \
    page, after signing in there: a yes in this chat approves nothing. send_status says what became of it; one \
    they leave for 24 hours counts as rejected. It comes from the account's own address. At most 20 plain \
    recipient addresses in all (Bcc goes only to the envelope), each on the user's recipient allowlist, 10 sends \
    an hour and 50 a day. sign and encrypt ask for OpenPGP as in create_draft. Send only what the user asked for \
    in their own message; when unsure, use create_draft.";
/// How long the answer to a call waits, so that the offer goes ahead of it: the client's stream ends with the answer.
const OFFER_LEAVES: Duration = Duration::from_millis(500);
const NOT_YOUR_SEND: &str = "There is no such send of yours.";
const OFFER: &str =
    "An agent wants to send an email. Read it on Merle's page, and approve or reject it there.";

#[derive(Debug, Deserialize, JsonSchema)]
struct SendRef {
    /// The send id that send_email returned.
    send: u64,
}

/// `send_email` as a server offers it.
pub(super) fn queues(mut tool: Tool) -> Tool {
    tool.description = Some(SEND_EMAIL.into());
    let annotations = ToolAnnotations::new().read_only(false).destructive(true);
    tool.annotations = Some(annotations.idempotent(false).open_world(true));
    tool
}

impl<C: Connect> MailServer<C> {
    /// Lets agents with a grant ask to send, for the owner to approve on the page at the address of `endpoint`. The
    /// address is Merle's own setting: nothing in a request changes it.
    #[must_use]
    pub fn approving_at(mut self, endpoint: &PublicEndpoint) -> Self {
        self.approval_page = Some(format!("https://{}{PAGE}", endpoint.host).into());
        self
    }

    pub(super) async fn queue_send(&self, args: &DraftArgs) -> Reply {
        let (account, mut draft) = self.compose(args, AgentAccess::Send, SEND_RECIPIENTS_MAX).await?;
        self.attach(args.attachments.as_deref().unwrap_or_default(), &mut draft)
            .await?;
        let agent = agent();
        let (grant, source) = agent.grant.zip(source()).ok_or(NOT_YOUR_SEND)?;
        let mut store = self.store();
        let now = SystemTime::now();
        let built = approval::built(&store, &draft).map_err(|error| error.to_string());
        let queued = built.and_then(|built| {
            let digest = approval::digest(&built, &draft);
            let by = AskedBy {
                grant,
                client: &agent.client,
                source: &source,
            };
            store
                .queue_send(&mut draft, by, &digest, now)
                .map_err(store_failed)?
                .map_err(refused_send)
        });
        let send = queued.inspect_err(|_| forget(&mut store, &draft.attachments))?;
        touched(Touched {
            account: Some(account.id),
            draft: Some(draft.id),
            message_id: None,
            send: Some(send),
        });
        log::info!("the grant {grant} queued send {send}, which waits for the owner");
        let queued = store.queued_send(send, now).map_err(store_failed)?;
        Ok(pretty(&told(&queued.ok_or(NOT_YOUR_SEND)?)))
    }

    /// What became of the send `id`, for the agent that asked for it.
    pub(super) fn state_of(&self, id: Option<u64>) -> Reply {
        let store = self.store();
        let send = id.map(|id| store.queued_send(id, SystemTime::now()));
        let send = send.transpose().map_err(store_failed)?.flatten();
        let own = send.filter(|send| Some(send.grant.id) == agent().grant);
        Ok(pretty(&told(&own.ok_or(NOT_YOUR_SEND)?)))
    }

    /// Offers the user the page where `send` waits, if their client opens links. The answer to give in place of the
    /// call's own, where the protocol has the client call again. Whatever the client answers decides nothing.
    pub(super) async fn offer_page(
        &self,
        context: &RequestContext<RoleServer>,
        send: u64,
    ) -> Option<CallToolResponse> {
        let page = self.approval_page.as_deref()?;
        let elicitation = context.client_capabilities()?.elicitation?;
        if !elicitation.supports_url() {
            return None;
        }
        let offer = ElicitRequest::new(ElicitRequestParams::UrlElicitationParams {
            meta: None,
            message: OFFER.into(),
            url: format!("{page}?send={send}"),
            elicitation_id: format!("send-{send}"),
        });
        if context.protocol_version() >= Some(ProtocolVersion::V_2026_07_28) {
            let offers = BTreeMap::from([("approval".to_owned(), InputRequest::Elicitation(offer))]);
            return Some(InputRequiredResult::new(Some(offers), Some(send.to_string())).into());
        }
        let offer = ServerRequest::ElicitRequest(offer);
        let offered = context
            .peer
            .send_cancellable_request(offer, PeerRequestOptions::no_options());
        match offered.await {
            Ok(offered) => drop(timeout(OFFER_LEAVES, offered.await_response()).await),
            Err(error) => log::warn!("the page for send {send} wasn't offered: {error}"),
        }
        None
    }
}

#[tool_router(router = send_router, vis = "pub(super)")]
impl<C: Connect> MailServer<C> {
    #[tool(
        description = "What became of an email you asked to send with send_email: waiting for the user, approved, sent, rejected, expired (they didn't answer in time, which counts as rejected), not_sent (approved, but the mail server or a check refused it) or maybe_sent (the mail server didn't confirm it).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn send_status(&self, Parameters(args): Parameters<SendRef>) -> Reply {
        self.state_of(Some(args.send))
    }
}

fn told(send: &QueuedSend) -> Value {
    let (state, note) = match send.state {
        AgentSendState::Pending => (
            "waiting",
            "Nothing is sent yet. The user approves or rejects it on Merle's own page, and nothing said here \
             counts as their answer. Do not queue it again.",
        ),
        AgentSendState::Approved => ("approved", "The user approved it, and it is on its way."),
        AgentSendState::Rejected => ("rejected", "The user rejected it. It was not sent."),
        AgentSendState::Expired => (
            "expired",
            "The user didn't answer in time, which counts as rejected. It was not sent.",
        ),
        AgentSendState::Sent => ("sent", "It was sent."),
        AgentSendState::Unconfirmed => (
            "maybe_sent",
            "It may have been sent: the mail server didn't confirm it. Do not queue it again.",
        ),
        AgentSendState::Returned => (
            "not_sent",
            "The user approved it, but it could not be sent. It is in their drafts.",
        ),
    };
    json!({
        "send": send.id,
        "state": state,
        "account": send.account.0,
        "expires": date(Some(send.expires_at)),
        "note": note,
    })
}
