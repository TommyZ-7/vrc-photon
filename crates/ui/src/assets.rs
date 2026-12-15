//! Application icon asset source. Only icons used by PhotoN and its
//! gpui-component widgets are embedded.

use gpui_kit::AssetSource;

gpui_kit::assets::icon_assets!(pub(crate) AppAssets, [
    Asterisk,
    Bell,
    BookOpen,
    Bot,
    ChartPie,
    Check,
    ChevronDown,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    CircleCheck,
    CircleX,
    Close,
    Copy,
    Delete,
    FileText,
    FolderOpen,
    GalleryVerticalEnd,
    Info,
    LayoutDashboard,
    Maximize,
    Minimize,
    PanelRight,
    Play,
    RefreshCw,
    Replace,
    RotateCw,
    Search,
    Settings,
    Star,
    TriangleAlert,
    WindowClose,
    WindowMaximize,
    WindowMinimize,
    WindowRestore,
]);

pub(crate) fn has_icon(path: &str) -> bool {
    matches!(AssetSource::load(&AppAssets, path), Ok(Some(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn app_assets_load_used_icons_and_reject_others() {
        assert!(has_icon(IconName::Search.path().as_ref()));
        assert!(has_icon(IconName::Check.path().as_ref()));
        assert!(!has_icon("icons/not-used.svg"));
        assert!(matches!(
            AssetSource::load(&AppAssets, "icons/not-used.svg"),
            Ok(None)
        ));
    }
}
