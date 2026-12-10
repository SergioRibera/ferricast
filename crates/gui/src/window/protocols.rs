use freya::prelude::*;

use super::{PAGE_PADDING, page_header};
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
    }
}
