//! Fields whose placeholder follows the language while they are on the screen.

use gpui::{Context, Window};
use gpui_component::input::{InputState, TextareaState};

use crate::i18n::{ActiveLanguage, t};

pub trait Translated: Sized {
    /// Shows the text of `key` while the field is empty.
    fn translated(self, key: &'static str, window: &Window, cx: &mut Context<Self>) -> Self;
}

macro_rules! translated {
    ($($state:ty),*) => {$(
        impl Translated for $state {
            fn translated(self, key: &'static str, window: &Window, cx: &mut Context<Self>) -> Self {
                cx.observe_global_in::<ActiveLanguage>(window, move |this, window, cx| {
                    this.set_placeholder(t(key), window, cx);
                })
                .detach();
                self.placeholder(t(key))
            }
        }
    )*};
}

translated!(InputState, TextareaState);
