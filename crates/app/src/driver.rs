//! Scripted, headless runs of the real `Inbox` that end in screenshots (#11, #13).
//!
//! GPUI Kit's own driver (`gpui-kit/driver`) is not in the published 0.13.0, so this is the
//! subset the UI checks need, with the same command names. It renders offscreen through
//! GPUI's WGPU headless renderer (Mesa lavapipe works without a GPU). Commands come one per
//! line on stdin, each gets a one-line JSON reply, and the exit code is 1 if any failed:
//!
//! ```text
//! open gallery        open the component gallery (or `open inbox`) and drive that window
//! resize 900x700      reopen the inbox in a window of that size
//! seed 10000          add a demo account: that many generated messages and five newsletters
//! deliver photos      put a message with photos and other files attached atop the last demo Inbox
//! deliver undownloaded  put a message whose body isn't downloaded atop the last demo Inbox
//! agent-send          have an agent ask to send a message from the first account, as over MCP
//! update-ready 0.4.0  show that version as downloaded and ready to install on restart
//! progress INBOX 3120 5040  report the newest account's sync that far through that mailbox
//! synced              report the newest account's sync done
//! key j 10            press a key, optionally repeated before the next frame
//! type from:ada       type text into whatever has focus
//! click add-account   click the element with that id, or a sidebar row as `alice@x.org/Archive`
//! drag row:2 alice@x.org/Archive  drag the third row of the list (or `message:<stored id>`) onto an element
//! hover archive       move the pointer over the element with that id
//! scroll all/Inbox 400  scroll what is under that element down 400 px (up when negative)
//! drop compose a.png  drop that file, relative to the working directory, on the element with that id
//! wait 500            advance the clock 500 ms, so animations and timers run
//! wait-idle 60000     wait, in real time, until sync, downloads and rendering are done
//! appearance dark     switch the theme to light or dark
//! status offline      show the last account offline (or syncing, refused, no-password)
//! fetching Drafts     show the last account's sync fetching that mailbox
//! body failed         show the open message's body failed to download (or fetching), if it isn't here
//! screenshot out.png  save the window as a PNG
//! notification-click 1  open UID 1 of the first account's Inbox, as a click on its notification does
//! ```
//!
//! `GPUI_KIT_DRIVER_SIZE=1280x800` sets the window size (the default) at scale factor 1. The
//! profile is `$RUST_MAIL_HOME`, or a temporary directory, with passwords kept in memory, the
//! local mail fixture's (`scripts/fixture/`) already among them, TLS that trusts the fixture, and
//! the fixture's accounts submitting mail to its SMTP server.
#![allow(clippy::print_stdout)] // guard: the driver answers each command on stdout

use std::io::BufRead as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use engine::autoconfig::{self, Net};
use engine::oauth::Client;
use engine::{MailKey, MailboxRole, SyncEvent, Uid};
use gpui_kit::base::Root;
use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Entity, ExternalPaths, FileDropEvent, HeadlessAppContext,
    InputEvent as _, KeyUpEvent, Keystroke, Pixels, ScrollDelta, SharedString, Size, point, px, size,
};
use tempfile::TempDir;

use crate::gallery::Gallery;
use crate::mail::Status;
use crate::profile::{HOME_VARIABLE, Profile};
use crate::{Body, Inbox, Mail, demo};

/// Set to `stdin` to run the driver instead of the app.
pub const MODE_VARIABLE: &str = "GPUI_KIT_DRIVER";
const SIZE_VARIABLE: &str = "GPUI_KIT_DRIVER_SIZE";
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const IDLE_POLL: Duration = Duration::from_millis(50);

/// The element `spec` names: `message:<id>` for a message row, an element's id, or a sidebar row
/// as `account/Mailbox`.
fn element(window: &gpui_kit::Window, spec: &str) -> Option<ElementId> {
    if let Some(id) = spec
        .strip_prefix("message:")
        .and_then(|id| id.parse::<u64>().ok())
    {
        return Some(("message", id).into());
    }
    let id = ElementId::from(SharedString::from(spec.to_owned()));
    if window.try_find(id.clone()).is_some() {
        return Some(id);
    }
    let own = ElementId::Name(spec.to_owned().into());
    window.find_all("sidebar-item").into_iter().find_map(|item| {
        let row = item
            .path()
            .iter()
            .find(|id| matches!(id, ElementId::NamedChild(named, _) if **named == own))?;
        Some(row.clone())
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum View {
    Inbox,
    Gallery,
}

/// A body still to come that `body` shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Waiting {
    Fetching,
    Failed,
}

#[derive(Debug, PartialEq)]
enum Command {
    Open(View),
    Resize(Size<Pixels>),
    Seed(usize),
    Deliver(&'static [u8]),
    Announce(&'static [u8]),
    AgentSend,
    UpdateReady(String),
    Progress {
        mailbox: String,
        done: usize,
        total: usize,
    },
    Synced,
    Key {
        key: String,
        count: usize,
    },
    Type(String),
    Click(String),
    Drag {
        from: String,
        to: String,
    },
    Hover(String),
    Scroll {
        target: String,
        pixels: f32,
    },
    Drop {
        target: String,
        path: PathBuf,
    },
    Wait(Duration),
    WaitIdle(Duration),
    Appearance(ThemeMode),
    Status(Status),
    Fetching(String),
    Body(Waiting),
    Screenshot(PathBuf),
    NotificationClick(u32),
}

/// `None` for blank lines and `#` comments.
fn parse(line: &str) -> Result<Option<Command>, String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return Ok(None);
    }
    let (name, argument) = line.split_once(' ').unwrap_or((line, ""));
    let argument = argument.trim();
    let milliseconds = |name: &str| {
        argument
            .parse()
            .map(Duration::from_millis)
            .map_err(|_| format!("{name}: expected milliseconds, got {argument:?}"))
    };
    let command = match name {
        "key" => {
            let (key, count) = argument.split_once(' ').unwrap_or((argument, "1"));
            let count = count
                .trim()
                .parse()
                .map_err(|_| format!("key: bad count {count:?}"))?;
            if key.is_empty() {
                return Err("key: missing key".into());
            }
            Command::Key {
                key: key.into(),
                count,
            }
        }
        "seed" => Command::Seed(
            argument
                .parse()
                .map_err(|_| format!("seed: expected a message count, got {argument:?}"))?,
        ),
        "agent-send" => Command::AgentSend,
        "update-ready" if !argument.is_empty() => Command::UpdateReady(argument.into()),
        "update-ready" => return Err("update-ready: missing version".into()),
        "progress" => match argument.split_whitespace().collect::<Vec<_>>()[..] {
            [mailbox, done, total] => match (done.parse(), total.parse()) {
                (Ok(done), Ok(total)) => Command::Progress {
                    mailbox: mailbox.into(),
                    done,
                    total,
                },
                _ => return Err(format!("progress: bad counts in {argument:?}")),
            },
            _ => return Err("progress: expected a mailbox, the messages stored and their total".into()),
        },
        "synced" => Command::Synced,
        "deliver" => match argument {
            "photos" => Command::Deliver(demo::PHOTOS),
            "undownloaded" => Command::Announce(demo::UNDOWNLOADED),
            _ => {
                return Err(format!(
                    "deliver: expected photos or undownloaded, got {argument:?}"
                ));
            }
        },
        "type" if !argument.is_empty() => Command::Type(argument.into()),
        "type" => return Err("type: missing text".into()),
        "click" if !argument.is_empty() => Command::Click(argument.into()),
        "click" => return Err("click: missing element id".into()),
        "drag" => match argument.split_once(' ') {
            Some((from, to)) if !to.trim().is_empty() => Command::Drag {
                from: from.into(),
                to: to.trim().into(),
            },
            _ => return Err("drag: expected the element to drag and the one to drop it on".into()),
        },
        "hover" if !argument.is_empty() => Command::Hover(argument.into()),
        "hover" => return Err("hover: missing element id".into()),
        "scroll" => match argument
            .split_once(' ')
            .map(|(target, pixels)| (target, pixels.trim().parse()))
        {
            Some((target, Ok(pixels))) => Command::Scroll {
                target: target.into(),
                pixels,
            },
            _ => return Err("scroll: expected an element id and pixels".into()),
        },
        "drop" => match argument.split_once(' ') {
            Some((target, path)) if !path.trim().is_empty() => Command::Drop {
                target: target.into(),
                path: path.trim().into(),
            },
            _ => return Err("drop: expected an element id and a file".into()),
        },
        "open" => match argument {
            "inbox" => Command::Open(View::Inbox),
            "gallery" => Command::Open(View::Gallery),
            _ => return Err(format!("open: expected inbox or gallery, got {argument:?}")),
        },
        "resize" => match parse_size(argument) {
            Some((width, height)) => Command::Resize(size(px(width), px(height))),
            None => return Err(format!("resize: expected WIDTHxHEIGHT, got {argument:?}")),
        },
        "wait" => Command::Wait(milliseconds("wait")?),
        "wait-idle" if argument.is_empty() => Command::WaitIdle(IDLE_TIMEOUT),
        "wait-idle" => Command::WaitIdle(milliseconds("wait-idle")?),
        "appearance" => match argument {
            "light" => Command::Appearance(ThemeMode::Light),
            "dark" => Command::Appearance(ThemeMode::Dark),
            _ => return Err(format!("appearance: expected light or dark, got {argument:?}")),
        },
        "status" => Command::Status(match argument {
            "syncing" => Status::Syncing,
            "offline" => Status::Offline,
            "refused" => Status::LoginRefused,
            "no-password" => Status::NoPassword,
            _ => {
                return Err(format!(
                    "status: expected syncing, offline, refused or no-password, got {argument:?}"
                ));
            }
        }),
        "fetching" if !argument.is_empty() => Command::Fetching(argument.into()),
        "fetching" => return Err("fetching: missing mailbox".into()),
        "body" => Command::Body(match argument {
            "fetching" => Waiting::Fetching,
            "failed" => Waiting::Failed,
            _ => return Err(format!("body: expected fetching or failed, got {argument:?}")),
        }),
        "screenshot" if !argument.is_empty() => Command::Screenshot(argument.into()),
        "screenshot" => return Err("screenshot: missing path".into()),
        "notification-click" => Command::NotificationClick(
            argument
                .parse()
                .map_err(|_| format!("notification-click: expected a UID, got {argument:?}"))?,
        ),
        _ => return Err(format!("unknown command {name:?}")),
    };
    Ok(Some(command))
}

fn parse_size(value: &str) -> Option<(f32, f32)> {
    let (width, height) = value.split_once('x')?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

/// The profile scripted runs and driver builds use: `$RUST_MAIL_HOME`, or a temporary directory
/// that lasts as long as the returned guard; passwords in memory, starting with the local
/// fixture's, so a later run on the same directory syncs the fixture accounts an earlier one
/// added; TLS that accepts the fixture's self-signed certificate.
pub fn profile() -> Result<(Profile, Option<TempDir>), String> {
    let (directory, scratch) = match std::env::var_os(HOME_VARIABLE) {
        Some(home) => (PathBuf::from(home), None),
        None => {
            let scratch = tempfile::tempdir().map_err(|error| error.to_string())?;
            (scratch.path().to_owned(), Some(scratch))
        }
    };
    std::fs::create_dir_all(&directory).map_err(|error| format!("{}: {error}", directory.display()))?;
    let mut profile = Profile::scratch(&directory);
    profile.tls = fixture::tls_config();
    profile.smtp = |server, password| {
        let mut server = server.clone();
        if server.host == fixture::HOST {
            server.port = fixture::SMTPS_PORT;
        }
        mail_smtp::Smtp::accepting_any_certificate(&server, password)
    };
    profile.autoconfig = Arc::new(DemoNet);
    profile.keys = Arc::new(DemoKeys);
    profile.oauth = Arc::new(|_| Some(demo_client()));
    for account in [fixture::ALICE, fixture::BOB] {
        profile
            .passwords
            .set(fixture::HOST, account.email, account.password)?;
    }
    Ok((profile, scratch))
}

/// An OAuth client for scripted runs, so the screens that sign in with a provider show; its pages
/// don't exist.
fn demo_client() -> Client {
    Client {
        authorize_url: "https://oauth.invalid/authorize".into(),
        token_url: "https://oauth.invalid/token".into(),
        client_id: "demo".into(),
        client_secret: None,
        scope: String::new(),
        extra: Vec::new(),
        redirect_host: "127.0.0.1".into(),
    }
}

/// Autoconfig for scripted runs, which must not reach the network: Thunderbird's provider
/// database knows example.com and gmail.com, and example.net's mail goes to example.com's server.
struct DemoNet;

const DEMO_CONFIG: &str = r#"<clientConfig version="1.1"><emailProvider id="example.com">
<displayName>Example Mail</displayName>
<incomingServer type="imap"><hostname>imap.example.com</hostname><port>993</port>
<socketType>SSL</socketType><username>%EMAILADDRESS%</username></incomingServer>
</emailProvider></clientConfig>"#;

impl Net for DemoNet {
    fn get(&self, url: &str) -> Option<String> {
        match url.strip_prefix(autoconfig::ISPDB)? {
            "example.com" => Some(DEMO_CONFIG.to_owned()),
            "gmail.com" => Some(DEMO_CONFIG.replace("example.com", "gmail.com")),
            _ => None,
        }
    }

    fn mx(&self, domain: &str) -> Option<String> {
        (domain == "example.net").then(|| "mx.example.com".to_owned())
    }
}

/// Key lookups for scripted runs, which must not reach the network: keys.openpgp.org knows
/// alice@example.org.
struct DemoKeys;

const DEMO_KEY: &str = include_str!("../../pgp/tests/fixtures/alice.pub.asc");

impl mail_pgp::KeyClient for DemoKeys {
    fn get(&self, url: &str) -> mail_pgp::Result<Option<Vec<u8>>> {
        Ok(url
            .ends_with("/by-email/alice%40example.org")
            .then(|| DEMO_KEY.as_bytes().to_vec()))
    }
}

struct Driver {
    cx: HeadlessAppContext,
    mail: Entity<Mail>,
    window: AnyWindowHandle,
    inbox: Option<Entity<Inbox>>,
    size: Size<Pixels>,
}

/// Runs the commands on stdin against a headless `Inbox` window; returns the exit code.
pub fn run() -> i32 {
    match start() {
        Ok((mut driver, _scratch)) => driver.run(),
        Err(error) => {
            println!("{{\"ok\":false,\"error\":{error:?}}}");
            1
        }
    }
}

fn start() -> Result<(Driver, Option<TempDir>), String> {
    let window_size = std::env::var(SIZE_VARIABLE)
        .ok()
        .and_then(|value| parse_size(&value))
        .map_or_else(crate::theme::window_size, |(width, height)| {
            size(px(width), px(height))
        });
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(crate::AppAssets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.allow_parking();
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::init(cx);
    });
    let (profile, scratch) = profile()?;
    let mail = cx.update(|cx| Mail::open(profile, cx))?;
    let (window, inbox) = open(&mut cx, &mail, View::Inbox, window_size)?;
    let driver = Driver {
        cx,
        mail,
        window,
        inbox,
        size: window_size,
    };
    Ok((driver, scratch))
}

fn open(
    cx: &mut HeadlessAppContext,
    mail: &Entity<Mail>,
    view: View,
    window_size: Size<Pixels>,
) -> Result<(AnyWindowHandle, Option<Entity<Inbox>>), String> {
    let mut inbox = None;
    let window = match view {
        View::Inbox => cx
            .open_window(window_size, |window, cx| {
                let view = cx.new(|cx| Inbox::new(mail.clone(), window, cx));
                inbox = Some(view.clone());
                cx.new(|cx| Root::new(view, window, cx))
            })
            .map(AnyWindowHandle::from),
        View::Gallery => cx
            .open_window(window_size, |window, cx| {
                let gallery = cx.new(|cx| Gallery::new(window, cx));
                cx.new(|cx| Root::new(gallery, window, cx))
            })
            .map(AnyWindowHandle::from),
    }
    .map_err(|error| format!("cannot open window: {error:#}"))?;
    cx.simulate_window_scale_factor_change(window, 1.);
    cx.update_window(window, |_, window, _| window.activate_window())
        .map_err(|error| error.to_string())?;
    cx.run_until_parked();
    Ok((window, inbox))
}

impl Driver {
    fn run(&mut self) -> i32 {
        let mut failed = false;
        for line in std::io::stdin().lock().lines() {
            let result = line
                .map_err(|error| error.to_string())
                .and_then(|line| parse(&line))
                .and_then(|command| command.map_or(Ok(None), |command| self.execute(command).map(Some)));
            match result {
                Ok(None) => {}
                Ok(Some(reply)) => println!("{{\"ok\":true{reply}}}"),
                Err(error) => {
                    failed = true;
                    println!("{{\"ok\":false,\"error\":{error:?}}}");
                }
            }
        }
        i32::from(failed)
    }

    fn on_window<R>(
        &mut self,
        f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> Result<R, String>,
    ) -> Result<R, String> {
        let result = self
            .cx
            .update_window(self.window, |_, window, cx| {
                window.render_frame(cx);
                f(window, cx)
            })
            .map_err(|error| error.to_string())?;
        self.cx.run_until_parked();
        result
    }

    fn execute(&mut self, command: Command) -> Result<String, String> {
        match command {
            Command::Open(view) => {
                (self.window, self.inbox) = open(&mut self.cx, &self.mail, view, self.size)?;
                Ok(format!(",\"view\":\"{view:?}\""))
            }
            Command::Resize(size) => {
                self.size = size;
                (self.window, self.inbox) = open(&mut self.cx, &self.mail, View::Inbox, size)?;
                Ok(format!(
                    ",\"size\":\"{}x{}\"",
                    f32::from(size.width),
                    f32::from(size.height)
                ))
            }
            Command::Seed(count) => {
                let started = Instant::now();
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        demo::seed(mail.store_mut(), count).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(
                    ",\"seeded\":{count},\"ms\":{}",
                    started.elapsed().as_millis()
                ))
            }
            Command::Deliver(raw) | Command::Announce(raw) => {
                let put = match command {
                    Command::Announce(_) => demo::announce,
                    _ => demo::deliver,
                };
                let mail = self.mail.clone();
                let delivered = self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let delivered = put(mail.store_mut(), raw).map_err(|error| error.to_string())?;
                        mail.reload(cx);
                        Ok::<_, String>(delivered)
                    })
                })?;
                self.cx.run_until_parked();
                let id = delivered.ok_or("deliver: seed a demo account first")?;
                Ok(format!(",\"message\":{}", id.0))
            }
            Command::AgentSend => {
                let mail = self.mail.clone();
                let send = self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let send = crate::agents::ask_for_demo_send(mail.store_mut())?;
                        mail.check_agents(cx);
                        Ok::<_, String>(send)
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"send\":{send}"))
            }
            Command::Status(status) => {
                let mail = self.mail.clone();
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        mail.set_status(
                            account.ok_or("status: seed a demo account first")?,
                            status.clone(),
                        );
                        mail.reload(cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"status\":\"{status:?}\""))
            }
            Command::Fetching(mailbox) => {
                let mail = self.mail.clone();
                let event = SyncEvent::Progress {
                    mailbox: mailbox.clone(),
                    done: 1,
                    total: 5,
                };
                self.cx.update(|cx| {
                    mail.update(cx, |mail, cx| {
                        let account = mail.accounts().last().map(|state| state.account.id);
                        mail.report_sync(account.ok_or("fetching: seed a demo account first")?, event, cx);
                        Ok::<_, String>(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"fetching\":{mailbox:?}"))
            }
            Command::Body(waiting) => {
                let inbox = self.inbox.clone().ok_or("body: the window shows no Inbox")?;
                let body = match waiting {
                    Waiting::Fetching => Body::Fetching,
                    Waiting::Failed => Body::Failed("network error: connection reset".into()),
                };
                self.cx.update(|cx| {
                    let reader = inbox.read(cx).reader().clone();
                    reader.update(cx, |reader, cx| {
                        let (key, message) = reader.shown().ok_or("body: no message is open")?;
                        if !reader.waits_for_body() {
                            return Err("body: the open message's body is here; open one not downloaded");
                        }
                        reader.set_body(key, message, body.into(), cx);
                        Ok(())
                    })
                })?;
                self.cx.run_until_parked();
                Ok(format!(",\"body\":\"{waiting:?}\""))
            }
            Command::UpdateReady(version) => {
                self.cx
                    .update(|cx| crate::update::pretend_ready(&version, cx))
                    .map_err(|error| error.to_string())?;
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Progress { mailbox, done, total } => {
                self.report_sync(SyncEvent::Progress { mailbox, done, total })?;
                Ok(format!(",\"done\":{done},\"total\":{total}"))
            }
            Command::Synced => {
                self.report_sync(SyncEvent::Watching)?;
                Ok(String::new())
            }
            Command::Key { key, count } => {
                self.on_window(|window, cx| {
                    let keystroke = Keystroke::parse_with_os(&key, cx.platform_info().os)
                        .map_err(|error| error.to_string())?;
                    for _ in 0..count {
                        window.dispatch_keystroke(keystroke.clone(), cx);
                        window.dispatch_event(
                            KeyUpEvent {
                                keystroke: keystroke.clone(),
                            }
                            .to_platform_input(),
                            cx,
                        );
                    }
                    Ok(())
                })?;
                Ok(format!(",\"key\":{key:?},\"count\":{count}"))
            }
            Command::Type(text) => {
                self.on_window(|window, cx| {
                    for character in text.chars() {
                        if character == ' ' {
                            let mut space = Keystroke::parse("space").map_err(|error| error.to_string())?;
                            space.key_char = Some(" ".into());
                            window.dispatch_keystroke(space, cx);
                            window.render_frame(cx);
                        } else {
                            window.input(&character.to_string(), cx);
                        }
                    }
                    Ok(())
                })?;
                Ok(format!(",\"typed\":{text:?}"))
            }
            Command::Click(id) => {
                self.on_window(|window, cx| {
                    let element = element(window, &id).ok_or_else(|| format!("click: no element {id:?}"))?;
                    window.click(element, cx);
                    Ok(())
                })?;
                Ok(format!(",\"click\":{id:?}"))
            }
            Command::Drag { from, to } => {
                let from = match from
                    .strip_prefix("row:")
                    .and_then(|row| row.parse::<usize>().ok())
                {
                    Some(row) => {
                        let inbox = self.inbox.clone().ok_or("drag: the window shows no Inbox")?;
                        let message = self
                            .cx
                            .update(|cx| inbox.update(cx, |inbox, cx| inbox.message_at_row(row, cx)));
                        format!(
                            "message:{}",
                            message.ok_or(format!("drag: the list has no row {row}"))?.0
                        )
                    }
                    None => from.clone(),
                };
                self.on_window(|window, cx| {
                    let source =
                        element(window, &from).ok_or_else(|| format!("drag: no element {from:?}"))?;
                    let target = element(window, &to).ok_or_else(|| format!("drag: no element {to:?}"))?;
                    window.drag_to(source, target, cx);
                    Ok(())
                })?;
                Ok(format!(",\"drag\":{from:?}"))
            }
            Command::Scroll { target, pixels } => {
                self.on_window(|window, cx| {
                    let element =
                        element(window, &target).ok_or_else(|| format!("scroll: no element {target:?}"))?;
                    window.scroll(
                        element,
                        ScrollDelta::Pixels(point(Pixels::ZERO, Pixels::from(-pixels))),
                        cx,
                    );
                    Ok(())
                })?;
                Ok(format!(",\"scroll\":{target:?}"))
            }
            Command::Hover(id) => {
                self.on_window(|window, cx| {
                    let id = SharedString::from(id.clone());
                    if window.try_find(id.clone()).is_none() {
                        return Err(format!("hover: no element {id:?}"));
                    }
                    window.hover(id, cx);
                    Ok(())
                })?;
                Ok(format!(",\"hover\":{id:?}"))
            }
            Command::Drop { target, path } => {
                let file = std::fs::canonicalize(&path)
                    .map_err(|error| format!("drop: {}: {error}", path.display()))?;
                self.on_window(|window, cx| {
                    let id = SharedString::from(target.clone());
                    let position = window
                        .try_find(id.clone())
                        .ok_or_else(|| format!("drop: no element {id:?}"))?
                        .bounds()
                        .center();
                    let paths = ExternalPaths(vec![file].into());
                    window.dispatch_event(FileDropEvent::Entered { position, paths }.to_platform_input(), cx);
                    window.render_frame(cx);
                    window.dispatch_event(FileDropEvent::Submit { position }.to_platform_input(), cx);
                    Ok(())
                })?;
                Ok(format!(",\"drop\":{:?}", path.display().to_string()))
            }
            Command::Wait(duration) => {
                self.cx.advance_clock(duration);
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::WaitIdle(timeout) => {
                let started = Instant::now();
                loop {
                    self.on_window(|_, _| Ok(()))?;
                    let inbox = self.inbox.clone();
                    if self
                        .cx
                        .update(|cx| inbox.is_none_or(|inbox| inbox.read(cx).settled(cx)))
                    {
                        return Ok(format!(",\"ms\":{}", started.elapsed().as_millis()));
                    }
                    if started.elapsed() > timeout {
                        return Err(format!("wait-idle: still busy after {timeout:?}"));
                    }
                    std::thread::sleep(IDLE_POLL);
                    self.cx.advance_clock(IDLE_POLL);
                }
            }
            Command::NotificationClick(uid) => {
                let key = self.first_inbox_key(uid)?;
                let inbox = self
                    .inbox
                    .clone()
                    .ok_or("notification-click: the window shows no Inbox")?;
                self.on_window(|window, cx| {
                    inbox.update(cx, |inbox, cx| inbox.open_message(key, window, cx));
                    Ok(())
                })?;
                Ok(format!(",\"uid\":{uid}"))
            }
            Command::Appearance(mode) => {
                self.cx.update(|cx| Theme::change(mode, None, cx));
                self.cx.run_until_parked();
                Ok(String::new())
            }
            Command::Screenshot(path) => {
                self.on_window(|_, _| Ok(()))?;
                let image = self
                    .cx
                    .capture_screenshot(self.window)
                    .map_err(|error| format!("screenshot failed: {error:#}"))?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|error| format!("{}: {error}", parent.display()))?;
                }
                image
                    .save(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Ok(format!(
                    ",\"path\":{:?},\"width\":{},\"height\":{}",
                    path.display().to_string(),
                    image.width(),
                    image.height()
                ))
            }
        }
    }

    /// Reports `event` for the newest account, as its sync does.
    fn report_sync(&mut self, event: SyncEvent) -> Result<(), String> {
        let mail = self.mail.clone();
        self.cx.update(|cx| {
            mail.update(cx, |mail, cx| {
                let account = mail
                    .accounts()
                    .last()
                    .map(|state| state.account.id)
                    .ok_or("there is no account")?;
                mail.report_sync(account, event, cx);
                Ok::<_, String>(())
            })
        })?;
        self.cx.run_until_parked();
        Ok(())
    }

    fn first_inbox_key(&mut self, uid: u32) -> Result<MailKey, String> {
        let mail = self.mail.clone();
        let account = self
            .cx
            .update(|cx| mail.read(cx).accounts().first().map(|state| state.account.id))
            .ok_or("notification-click: there is no account")?;
        let mailboxes = self.cx.update(|cx| mail.read(cx).store().mailboxes(account));
        let (mailbox, _) = mailboxes
            .map_err(|error| error.to_string())?
            .into_iter()
            .find(|(_, mailbox)| mailbox.role == Some(MailboxRole::Inbox))
            .ok_or("notification-click: the account has no Inbox")?;
        let uid = Uid::new(uid).ok_or("notification-click: UIDs start at 1")?;
        Ok(MailKey {
            account,
            mailbox,
            uid,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_and_comments_are_skipped() {
        assert_eq!(parse("  # scroll down"), Ok(None));
        assert_eq!(parse(""), Ok(None));
    }

    #[test]
    fn drop_takes_an_element_and_a_file() {
        assert_eq!(
            parse("drop compose notes from Tuesday.txt"),
            Ok(Some(Command::Drop {
                target: "compose".into(),
                path: "notes from Tuesday.txt".into()
            }))
        );
        assert!(parse("drop compose").is_err());
    }

    #[test]
    fn the_reader_flows_parse() {
        let flows = [
            include_str!("../../../scripts/ui/reader.txt"),
            include_str!("../../../scripts/ui/fixture/reader.txt"),
        ];
        for line in flows.iter().flat_map(|flow| flow.lines()) {
            assert!(parse(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn deliver_names_a_built_in_message() {
        assert_eq!(parse("deliver photos"), Ok(Some(Command::Deliver(demo::PHOTOS))));
        assert_eq!(
            parse("deliver undownloaded"),
            Ok(Some(Command::Announce(demo::UNDOWNLOADED)))
        );
        assert!(parse("deliver").is_err());
        assert!(parse("deliver mail.eml").is_err());
    }

    #[test]
    fn resize_takes_a_width_and_a_height() {
        assert_eq!(
            [parse("resize 900x700"), parse("resize 900")],
            [
                Ok(Some(Command::Resize(size(
                    Pixels::from(900.),
                    Pixels::from(700.)
                )))),
                Err("resize: expected WIDTHxHEIGHT, got \"900\"".into()),
            ]
        );
    }

    #[test]
    fn key_defaults_to_one_press() {
        assert_eq!(
            parse("key j"),
            Ok(Some(Command::Key {
                key: "j".into(),
                count: 1
            }))
        );
    }

    #[test]
    fn key_takes_a_repeat_count() {
        assert_eq!(
            parse("key down 4999"),
            Ok(Some(Command::Key {
                key: "down".into(),
                count: 4999
            }))
        );
    }

    #[test]
    fn type_keeps_the_text_after_the_command() {
        assert_eq!(
            parse("type from:ada  invoice"),
            Ok(Some(Command::Type("from:ada  invoice".into())))
        );
        assert!(parse("type").is_err());
    }

    #[test]
    fn hover_names_an_element() {
        assert_eq!(parse("hover archive"), Ok(Some(Command::Hover("archive".into()))));
        assert!(parse("hover").is_err());
    }

    #[test]
    fn click_names_an_element() {
        assert_eq!(
            parse("click alice@rust-mail.test/Archive"),
            Ok(Some(Command::Click("alice@rust-mail.test/Archive".into())))
        );
        assert!(parse("click").is_err());
    }

    #[test]
    fn drag_names_the_element_dragged_and_the_one_dropped_on() {
        assert_eq!(
            parse("drag row:3 alice@x.org/Archive"),
            Ok(Some(Command::Drag {
                from: "row:3".into(),
                to: "alice@x.org/Archive".into()
            }))
        );
        assert!(parse("drag row:3").is_err());
    }

    #[test]
    fn scroll_names_an_element_and_pixels() {
        assert_eq!(
            parse("scroll all/Inbox -400"),
            Ok(Some(Command::Scroll {
                target: "all/Inbox".into(),
                pixels: -400.
            }))
        );
        assert!(parse("scroll all/Inbox").is_err());
        assert!(parse("scroll all/Inbox far").is_err());
    }

    #[test]
    fn progress_takes_a_mailbox_and_counts() {
        assert_eq!(
            parse("progress INBOX 3120 5040"),
            Ok(Some(Command::Progress {
                mailbox: "INBOX".into(),
                done: 3120,
                total: 5040
            }))
        );
        assert!(parse("progress INBOX 3120").is_err());
        assert!(parse("progress INBOX many 5040").is_err());
        assert_eq!(parse("synced"), Ok(Some(Command::Synced)));
    }

    #[test]
    fn seed_takes_a_message_count() {
        assert_eq!(parse("seed 10000"), Ok(Some(Command::Seed(10_000))));
        assert!(parse("seed lots").is_err());
    }

    #[test]
    fn appearance_accepts_light_and_dark_only() {
        assert_eq!(
            parse("appearance dark"),
            Ok(Some(Command::Appearance(ThemeMode::Dark)))
        );
        assert!(parse("appearance sepia").is_err());
    }

    #[test]
    fn screenshot_needs_a_path() {
        assert_eq!(
            parse("screenshot evidence/11/a.png"),
            Ok(Some(Command::Screenshot("evidence/11/a.png".into())))
        );
        assert!(parse("screenshot").is_err());
    }

    #[test]
    fn open_names_a_window() {
        assert_eq!(parse("open gallery"), Ok(Some(Command::Open(View::Gallery))));
        assert!(parse("open settings").is_err());
    }

    #[test]
    fn wait_takes_milliseconds() {
        assert_eq!(
            parse("wait 500"),
            Ok(Some(Command::Wait(Duration::from_millis(500))))
        );
        assert!(parse("wait soon").is_err());
    }

    #[test]
    fn wait_idle_has_a_default_limit() {
        assert_eq!(parse("wait-idle"), Ok(Some(Command::WaitIdle(IDLE_TIMEOUT))));
        assert_eq!(
            parse("wait-idle 5000"),
            Ok(Some(Command::WaitIdle(Duration::from_secs(5))))
        );
    }

    #[test]
    fn notification_click_takes_a_uid() {
        assert_eq!(
            parse("notification-click 7"),
            Ok(Some(Command::NotificationClick(7)))
        );
        assert!(parse("notification-click latest").is_err());
    }

    #[test]
    fn status_and_body_name_the_state_to_show() {
        assert_eq!(
            parse("status refused"),
            Ok(Some(Command::Status(Status::LoginRefused)))
        );
        assert_eq!(parse("body failed"), Ok(Some(Command::Body(Waiting::Failed))));
        assert_eq!(
            parse("fetching Drafts"),
            Ok(Some(Command::Fetching("Drafts".into())))
        );
        assert!(parse("fetching").is_err());
        assert!(parse("status lost").is_err());
        assert!(parse("body missing").is_err());
    }

    #[test]
    fn the_states_flow_screenshots_each_state_in_light_and_dark() {
        let commands: Vec<Command> = include_str!("../../../scripts/ui/states.txt")
            .lines()
            .filter_map(|line| parse(line).unwrap_or_else(|error| panic!("{line:?}: {error}")))
            .collect();
        let shots: Vec<String> = commands
            .iter()
            .filter_map(|command| match command {
                Command::Screenshot(path) => Some(path.display().to_string()),
                _ => None,
            })
            .collect();
        let states = [
            "body-loading",
            "body-error",
            "offline",
            "login-refused",
            "empty-folder",
            "loading-rows",
            "inbox-zero",
            "gallery",
        ];
        let missing: Vec<String> = states
            .iter()
            .flat_map(|state| ["light", "dark"].map(|mode| format!("states-{state}-{mode}.png")))
            .filter(|shot| !shots.contains(shot))
            .collect();
        let sizes: Vec<&Command> = commands
            .iter()
            .filter(|command| matches!(command, Command::Resize(_)))
            .collect();
        assert_eq!(missing, Vec::<String>::new());
        assert_eq!(
            sizes,
            vec![&Command::Resize(size(Pixels::from(1280.), Pixels::from(800.)))]
        );
    }

    #[test]
    fn the_states_flow_sets_each_shots_appearance_after_the_last_open() {
        let mut mode = None;
        let mut mismatched = Vec::new();
        for line in include_str!("../../../scripts/ui/states.txt").lines() {
            match parse(line) {
                Ok(Some(Command::Open(_))) => mode = None,
                Ok(Some(Command::Appearance(set))) => mode = Some(set),
                Ok(Some(Command::Screenshot(path))) => {
                    let name = path.display().to_string();
                    let expected = if name.ends_with("-dark.png") {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    if mode != Some(expected) {
                        mismatched.push(name);
                    }
                }
                _ => {}
            }
        }
        assert_eq!(mismatched, Vec::<String>::new());
    }

    #[test]
    fn unknown_commands_are_errors() {
        assert!(parse("drag label:Save").is_err());
    }

    #[test]
    fn size_parses_width_by_height() {
        assert_eq!(parse_size("900x700"), Some((900., 700.)));
        assert_eq!(parse_size("900"), None);
    }
}
