//! The desktop's assets: the kit's own icons, and the Lucide icons this app
//! uses beyond them, embedded. The browser fetches any icon from the page's
//! `assets/<12-hex>/assets/icons/`, so it needs no list.

use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

gpui_kit::assets::icon_assets!(
    AppIcons,
    [
        ArchiveRestore,
        AtSign,
        Bell,
        BellDot,
        Braces,
        ChevronsDownUp,
        CircleDot,
        CircleUser,
        ClipboardPaste,
        Clock,
        Cloud,
        CloudOff,
        CloudUpload,
        Columns2,
        Cookie,
        CopyPlus,
        DatabaseBackup,
        Download,
        FileCode,
        FilePlus,
        FolderInput,
        FolderPlus,
        Funnel,
        Gauge,
        GitPullRequest,
        GitPullRequestCreate,
        Heading,
        Import,
        Infinity,
        KeyRound,
        Keyboard,
        ListPlus,
        ListTree,
        Lock,
        LockOpen,
        LogOut,
        MessageSquare,
        Monitor,
        MonitorSmartphone,
        PanelLeft,
        PanelLeftClose,
        PanelLeftOpen,
        Paperclip,
        Pencil,
        Pin,
        PinOff,
        Play,
        Plug,
        Rows2,
        Send,
        Server,
        Table,
        Tag,
        Tags,
        Terminal,
        Trash,
        TriangleAlert,
        Undo2,
        Ungroup,
        UserCog,
        Users,
        WandSparkles
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match AppIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(AppIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    #[test]
    fn every_icon_the_app_uses_is_embedded() {
        for icon in [
            IconName::ArchiveRestore,
            IconName::AtSign,
            IconName::Bell,
            IconName::BellDot,
            IconName::Braces,
            IconName::ChevronsDownUp,
            IconName::CircleDot,
            IconName::CircleUser,
            IconName::ClipboardPaste,
            IconName::Clock,
            IconName::Cloud,
            IconName::CloudOff,
            IconName::CloudUpload,
            IconName::Columns2,
            IconName::Cookie,
            IconName::CopyPlus,
            IconName::DatabaseBackup,
            IconName::Download,
            IconName::FileCode,
            IconName::FilePlus,
            IconName::FolderInput,
            IconName::FolderPlus,
            IconName::Funnel,
            IconName::Gauge,
            IconName::GitPullRequest,
            IconName::GitPullRequestCreate,
            IconName::Heading,
            IconName::Import,
            IconName::Infinity,
            IconName::KeyRound,
            IconName::Keyboard,
            IconName::ListPlus,
            IconName::ListTree,
            IconName::Lock,
            IconName::LockOpen,
            IconName::LogOut,
            IconName::MessageSquare,
            IconName::Monitor,
            IconName::MonitorSmartphone,
            IconName::PanelLeft,
            IconName::PanelLeftClose,
            IconName::PanelLeftOpen,
            IconName::Paperclip,
            IconName::Pencil,
            IconName::Pin,
            IconName::PinOff,
            IconName::Play,
            IconName::Rows2,
            IconName::Send,
            IconName::Server,
            IconName::Table,
            IconName::Tag,
            IconName::Tags,
            IconName::Terminal,
            IconName::Trash,
            IconName::TriangleAlert,
            IconName::Undo2,
            IconName::Ungroup,
            IconName::UserCog,
            IconName::Users,
            IconName::WandSparkles,
            IconName::FolderOpen,
            IconName::Folder,
            IconName::Globe,
            IconName::Search,
            IconName::Settings,
        ] {
            let path = icon.path();
            assert!(Assets.load(&path).ok().flatten().is_some(), "{path} is missing");
        }
    }
}
