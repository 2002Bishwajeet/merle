//! What gravatar.com has for the address of each account, asked for only when the user wants to know
//! (docs/DESIGN.md, "Photos" and "Settings").

use std::io::Cursor;

use engine::AccountId;
use gpui_kit::{AppContext as _, Context, Task};
use mail_store::GravatarAnswer;

use super::{AccountState, Mail, MailEvent};
use crate::gravatar::Missing;
use crate::photo::{Photo, Picture};

/// The side of the picture asked for: the user may still move it in the circle.
const ASKED_SIDE: u32 = 256;

/// What gravatar.com last answered about `address`: the picture it has, or none.
pub(crate) struct OnGravatar {
    address: String,
    pub(crate) photo: Option<Photo>,
}

impl OnGravatar {
    pub(super) fn kept(answer: GravatarAnswer) -> Self {
        Self {
            address: answer.address,
            photo: answer.png.as_deref().and_then(Photo::decode),
        }
    }
}

impl AccountState {
    /// What gravatar.com last answered about the address the account has now, if it was asked.
    pub(crate) fn on_gravatar(&self) -> Option<&OnGravatar> {
        let answered = self.gravatar.as_ref()?;
        answered
            .address
            .eq_ignore_ascii_case(&self.email())
            .then_some(answered)
    }
}

impl Mail {
    /// Asks gravatar.com for the picture of `account`'s address, off the UI thread, and keeps the answer.
    pub(crate) fn ask_gravatar(
        &self,
        account: AccountId,
        cx: &mut Context<Self>,
    ) -> Task<Result<Picture, Missing>> {
        let Some(saved) = self.account(account) else {
            return Task::ready(Err(Missing::Unreachable));
        };
        let address = saved.identities.default_identity().email;
        let (gravatar, store) = (self.profile.gravatar.clone(), self.bodies());
        let asking = cx.background_spawn(async move {
            let found = gravatar.picture(&address, ASKED_SIDE).and_then(|bytes| {
                let picture = Picture::decode(Cursor::new(bytes)).map_err(|_| Missing::Unfit)?;
                let png = picture.gravatar_png().map_err(|_| Missing::Unfit)?;
                Ok((picture, png))
            });
            let (found, png) = match found {
                Ok((picture, png)) => (Ok(picture), Some(png)),
                Err(Missing::None) => (Err(Missing::None), None),
                Err(missing) => return (Err(missing), None),
            };
            let answer = GravatarAnswer { address, png };
            let kept = store.with_store(|store| store.set_gravatar_answer(account, &answer));
            if let Err(error) = kept {
                log::warn!("what gravatar.com answered wasn't kept: {error}");
            }
            (found, Some(OnGravatar::kept(answer)))
        });
        cx.spawn(async move |this, cx| {
            let (found, answered) = asking.await;
            if let Some(answered) = answered {
                this.update(cx, |mail, cx| mail.show_on_gravatar(account, answered, cx))
                    .ok();
            }
            found
        })
    }

    fn show_on_gravatar(&mut self, account: AccountId, answered: OnGravatar, cx: &mut Context<Self>) {
        let Some(state) = self.accounts.iter_mut().find(|state| state.account.id == account) else {
            return;
        };
        if let Some(photo) = state.gravatar.replace(answered).and_then(|old| old.photo) {
            photo.drop_images(cx);
        }
        cx.emit(MailEvent::Changed);
        cx.notify();
    }

    /// Shows `account` as if gravatar.com had answered with `picture`, or that it has none.
    #[cfg(any(test, feature = "driver"))]
    pub(crate) fn show_gravatar_answer(
        &mut self,
        account: AccountId,
        picture: Option<&[u8]>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let state = self.accounts.iter().find(|state| state.account.id == account);
        let address = state.ok_or("the account was removed")?.email();
        let png = match picture {
            Some(picture) => Some(Picture::decode(Cursor::new(picture))?.gravatar_png()?),
            None => None,
        };
        self.show_on_gravatar(account, OnGravatar::kept(GravatarAnswer { address, png }), cx);
        Ok(())
    }
}
