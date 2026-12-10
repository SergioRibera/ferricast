use freya::prelude::*;

use super::{PAGE_PADDING, page_header};
use crate::ui::use_palette;

#[derive(Clone, Copy, PartialEq)]
pub struct ActivityPage;

impl Component for ActivityPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        rect()
            .expanded()
            .padding(PAGE_PADDING)
            .child(page_header(&p, "Activity", None))
    }
}
