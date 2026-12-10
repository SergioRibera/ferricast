use freya::prelude::*;

#[derive(Clone, Copy, PartialEq)]
pub struct PermissionsTab;

impl Component for PermissionsTab {
    fn render(&self) -> impl IntoElement {
        rect().width(Size::fill())
    }
}
