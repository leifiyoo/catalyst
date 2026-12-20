use gpui_kit::{AssetSource, SharedString};
use std::borrow::Cow;

pub(super) struct Assets;
pub(super) const MARK: &str = "catalyst/mark.png";

// Keep GPUI Kit's existing icon paths so buttons and inputs can use Tabler, and the
// page dock uses Hugeicons (MIT, resources/hugeicons/LICENSE),
// without changing their APIs. Unmapped toolkit assets still use its catalog.
macro_rules! tabler_icons {
    ($($path:literal => $name:literal),+ $(,)?) => {
        const TABLER: &[(&str, &[u8])] = &[
            $(($path, include_bytes!(concat!("../../resources/", $name, ".svg")))),+
        ];
    };
}

tabler_icons! {
    "icons/house.svg" => "hugeicons/home",
    "icons/server.svg" => "hugeicons/server",
    "icons/chart-no-axes-column.svg" => "hugeicons/analytics",
    "icons/settings.svg" => "hugeicons/settings",
    "icons/message-circle.svg" => "hugeicons/chat",
    "icons/chevron-left.svg" => "tabler/chevron-left",
    "icons/chevron-right.svg" => "tabler/chevron-right",
    "icons/search.svg" => "tabler/search",
    "icons/check.svg" => "tabler/check",
    "icons/close.svg" => "tabler/x",
    "icons/x.svg" => "tabler/x",
    "icons/delete.svg" => "tabler/trash",
    "icons/trash.svg" => "tabler/trash",
    "icons/refresh-cw.svg" => "tabler/refresh",
    "icons/maximize.svg" => "tabler/maximize",
    "icons/folder.svg" => "tabler/folder",
    "icons/folder-open.svg" => "tabler/folder-open",
    "icons/file-text.svg" => "tabler/file-description",
    "icons/ellipsis.svg" => "tabler/dots",
    "icons/eye.svg" => "tabler/eye",
    "icons/eye-off.svg" => "tabler/eye-off",
    "icons/download.svg" => "tabler/download",
    "icons/copy.svg" => "tabler/copy",
    "icons/house-filled.svg" => "hugeicons/home-filled",
    "icons/server-filled.svg" => "hugeicons/server-filled",
    "icons/chart-filled.svg" => "hugeicons/analytics-filled",
    "icons/settings-filled.svg" => "hugeicons/settings-filled",
    "icons/message-circle-filled.svg" => "hugeicons/chat-filled",
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if path == MARK {
            // Prefilter at 2× the 36 px slot; the GPU atlas has no mipmaps.
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../resources/logo-dashboard.png"
            ))));
        }
        if let Some((_, bytes)) = TABLER.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        gpui_kit::assets::AllAssets.load(path)
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut files = gpui_kit::assets::AllAssets.list(path)?;
        files.retain(|file| TABLER.iter().all(|(name, _)| *name != file.as_str()));
        files.extend(
            TABLER
                .iter()
                .map(|(name, _)| *name)
                .chain([MARK])
                .filter(|name| name.starts_with(path))
                .map(SharedString::from),
        );
        Ok(files)
    }
}
