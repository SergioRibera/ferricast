//! Settings page: title, pill tab bar, the selected tab.

use freya::prelude::*;
use freya::radio::use_radio;

use super::{PAGE_PADDING, page_header};
use crate::state::{AppChannel, AppState, SettingsTab};
use crate::ui::use_palette;

mod about;
mod capture;
mod codecs;
mod general;
mod gpu;
mod permissions;
pub mod protocols;
mod receiver;

#[derive(Clone, Copy, PartialEq)]
pub struct SettingsPage;

impl Component for SettingsPage {
    fn render(&self) -> impl IntoElement {
        let p = use_palette();
        let nav = use_radio::<AppState, AppChannel>(AppChannel::Navigation);
        let tab = nav.read().settings_tab;
        rect()
            .expanded()
            .padding(PAGE_PADDING)
            .child(page_header(&p, "Settings", None))
            .child(match tab {
                SettingsTab::General => general::GeneralTab.into_element(),
                SettingsTab::Protocols => protocols::ProtocolsTab.into_element(),
                SettingsTab::Codecs => codecs::CodecsTab.into_element(),
                SettingsTab::Capture => capture::CaptureTab.into_element(),
                SettingsTab::Gpu => gpu::GpuTab.into_element(),
                SettingsTab::Receiver => receiver::ReceiverTab.into_element(),
                SettingsTab::Permissions => permissions::PermissionsTab.into_element(),
                SettingsTab::About => about::AboutTab.into_element(),
            })
    }
}
