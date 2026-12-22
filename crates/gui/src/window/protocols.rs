//! The sidebar's Protocols page: the Settings · Protocols cards on their
//! own page.

use freya::prelude::*;

use super::settings::protocols::{ProtocolsTab, subtitle};
use super::{Room, page_header};
use crate::ui::use_palette;

#[derive(Clone, Copy, PartialEq)]
pub struct ProtocolsPage;

impl Component for ProtocolsPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        ScrollView::new().expanded().child(
            rect()
                .width(Size::fill())
                .padding(Room::current().page_padding())
                .spacing(24.)
                .child(page_header(&p, "Protocols", Some(subtitle())))
                .child(ProtocolsTab),
        )
    }
}
