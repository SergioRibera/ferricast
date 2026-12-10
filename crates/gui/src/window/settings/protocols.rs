use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct ProtocolsTab;

impl Component for ProtocolsTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
