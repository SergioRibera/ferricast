//! The sidebar's Protocols page: the Settings · Protocols cards on their
//! own page.

use freya::prelude::*;

use super::{PAGE_PADDING, page_header};
use super::settings::protocols::ProtocolsTab;
use crate::ui::use_palette;

#[derive(Clone, Copy, PartialEq)]
pub struct ProtocolsPage;

impl Component for ProtocolsPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .expanded()
            .padding(PAGE_PADDING)
            .child(page_header(&p, "Protocols", None))
            .child(ProtocolsTab)
    }
}
