//! How many notifications an app has that the person hasn't seen: counted
//! from the ones the notch already mirrors, until they go away in Windows
//! or the app is brought to the front.

use std::collections::HashMap;

use crate::notifications::store::NotifItem;

/// The highest number a badge spells out.
const MAX_SHOWN: usize = 99;

#[derive(Default)]
pub struct Badges {
    /// Notification id to (lowercase app id, already seen).
    items: HashMap<u32, (String, bool)>,
}

impl Badges {
    /// Windows' notifications changed.
    pub fn update(&mut self, all: &[NotifItem]) {
        let mut next = HashMap::with_capacity(all.len());
        for n in all.iter().filter(|n| !n.aumid.is_empty()) {
            let app = n.aumid.to_lowercase();
            let seen = self.items.get(&n.id).is_some_and(|(old, seen)| old == &app && *seen);
            next.insert(n.id, (app, seen));
        }
        self.items = next;
    }

    /// The app with these ids (lower case) is in front: all of its are seen.
    pub fn saw(&mut self, app_ids: &[String]) {
        for (app, seen) in self.items.values_mut() {
            if app_ids.contains(app) {
                *seen = true;
            }
        }
    }

    pub fn for_button(&self, ids: &[String], style: crate::config::BadgeStyle, hint: FeishuHint, flashing: bool, active: bool) -> Option<Badge> {
        let unread = self.count(ids);
        if !active && ids.iter().any(|id| is_feishu(id)) {
            hint.display(unread, flashing, style)
        } else {
            badge(unread, style)
        }
    }

    pub fn count(&self, app_ids: &[String]) -> usize {
        self.items.values().filter(|(app, seen)| !*seen && app_ids.contains(app)).count()
    }
}

#[derive(Debug, PartialEq)]
pub enum Badge {
    Count(String),
    Dot,
}

pub fn badge(n: usize, style: crate::config::BadgeStyle) -> Option<Badge> {
    use crate::config::BadgeStyle;
    match style {
        BadgeStyle::Count => label(n).map(Badge::Count),
        BadgeStyle::Dot => (n > 0).then_some(Badge::Dot),
    }
}

/// A desktop window can supply just its executable, while a notification
/// uses the id of the Start menu shortcut.
pub const FEISHU_ID: &str = "com.electron.feishu";

pub fn is_feishu(id_or_path: &str) -> bool {
    id_or_path.eq_ignore_ascii_case(FEISHU_ID)
        || id_or_path.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("Feishu.exe"))
}

/// A tray hint can mean unread without revealing a count. Never turn a
/// flash into a made-up number or add tray counts to Windows notifications.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeishuHint {
    #[default]
    None,
    Dot,
    Count(usize),
}

impl FeishuHint {
    pub fn from_tray(tip: &str, red: bool) -> Self {
        let tip = tip.trim();
        let text = tip.strip_prefix("飞书").or_else(|| tip.strip_prefix("Feishu")).unwrap_or(tip);
        let text = text.trim_start_matches([' ', ':', '：', '-', '(', '（', '[']).trim_end_matches([' ', ')', '）', ']']);
        for suffix in ["条未读消息", "条新消息", "条未读", " unread messages", " unread message"] {
            if let Some(digits) = text.strip_suffix(suffix)
                && let Ok(n) = digits.trim().parse::<usize>()
            {
                return if n == 0 { Self::None } else { Self::Count(n) };
            }
        }
        if red || matches!(text, "有新消息" | "有未读消息" | "未读消息" | "New message" | "Unread messages") {
            Self::Dot
        } else {
            Self::None
        }
    }

    pub fn display(self, windows: usize, flashing: bool, style: crate::config::BadgeStyle) -> Option<Badge> {
        let n = match self { Self::Count(n) => n, _ => windows };
        badge(n, style).or_else(|| (flashing || self == Self::Dot).then_some(Badge::Dot))
    }
}

/// Inspect only Feishu's own tray artwork, not the desktop. Look for
/// a cluster of opaque red pixels in the upper right of a 24px BGRA icon.
pub fn red_corner(pixels: &[u8]) -> bool {
    pixels.chunks_exact(4).take(24 * 12).enumerate().filter(|(i, p)| {
        i % 24 >= 12 && p[3] >= 150 && p[2] >= 150 && p[2].saturating_sub(p[1]) >= 65 && p[2].saturating_sub(p[0]) >= 50
    }).take(6).count() == 6
}

/// What a badge says; nothing for none.
pub fn label(n: usize) -> Option<String> {
    match n {
        0 => None,
        n if n > MAX_SHOWN => Some(format!("{MAX_SHOWN}+")),
        n => Some(n.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: u32, aumid: &str) -> NotifItem {
        NotifItem { id, aumid: aumid.into(), app: String::new(), title: String::new(), body: String::new(), at_ms: 0 }
    }

    #[test]
    fn unseen_notifications_are_counted_per_app_in_any_case() {
        let mut b = Badges::default();
        b.update(&[note(1, "Chat.App!Main"), note(2, "chat.app!main"), note(3, "Mail")]);
        let chat = ["chat.app!main".to_string()];
        assert_eq!((b.count(&chat), b.count(&["mail".into()]), b.count(&["x".into()])), (2, 1, 0));
        // Opening it clears them; a new one counts from one again.
        b.saw(&chat);
        assert_eq!(b.count(&chat), 0);
        b.update(&[note(1, "chat.app!main"), note(4, "chat.app!main")]);
        assert_eq!(b.count(&chat), 1);
        b.update(&[]);
        assert_eq!(b.count(&chat), 0);
    }

    #[test]
    fn switching_style_keeps_the_count_and_clears_both_styles_when_read() {
        use crate::config::BadgeStyle::{Count, Dot};
        let mut b = Badges::default();
        let ids = ["chat".to_string()];
        b.update(&[note(1, "Chat"), note(2, "Chat")]);
        assert_eq!(badge(b.count(&ids), Dot), Some(Badge::Dot));
        assert_eq!(badge(b.count(&ids), Count), Some(Badge::Count("2".into())));
        assert_eq!(badge(100, Count), Some(Badge::Count("99+".into())));
        b.saw(&ids);
        assert_eq!(badge(b.count(&ids), Count), None);
        assert_eq!(badge(b.count(&ids), Dot), None);
    }

    #[test]
    fn feishu_falls_back_to_a_dot_only_when_there_is_an_unread_signal() {
        use crate::config::BadgeStyle::{Count, Dot};
        assert!(is_feishu(r"C:\Feishu\app\Feishu.exe"));
        assert!(is_feishu("com.electron.Feishu"));
        assert!(!is_feishu("NotFeishu.exe"));
        assert!(!is_feishu("com.electron.FeishuHelper"));
        assert_eq!(FeishuHint::None.display(0, false, Count), None);
        assert_eq!(FeishuHint::None.display(0, true, Count), Some(Badge::Dot));
        assert_eq!(FeishuHint::Dot.display(0, false, Count), Some(Badge::Dot));
        assert_eq!(FeishuHint::Dot.display(3, true, Count), Some(Badge::Count("3".into())));
        let tip = FeishuHint::from_tray("飞书（2条未读消息）", true);
        assert_eq!(tip.display(1, true, Count), Some(Badge::Count("2".into())));
        assert_eq!(tip.display(1, true, Dot), Some(Badge::Dot));
        assert_eq!(FeishuHint::from_tray("飞书 2026", false), FeishuHint::None);
        assert_eq!(FeishuHint::from_tray("飞书", true), FeishuHint::Dot);
    }

    #[test]
    fn a_flash_adds_a_dot_only_to_feishu_until_activation() {
        use crate::config::BadgeStyle::Count;
        use super::super::tasks::{TaskList, TaskWindow};
        let mut tasks = TaskList::new();
        tasks.upsert(TaskWindow { hwnd: 7, exe: "Feishu.exe".into(), aumid: None, title: String::new() });
        let ids = [tasks.groups()[0].key.clone()];
        let badges = Badges::default();
        assert!(tasks.flash(7));
        let flashing = tasks.groups()[0].flashing;
        assert!(flashing);
        assert_eq!(badges.for_button(&ids, Count, FeishuHint::None, flashing, false), Some(Badge::Dot));
        assert_eq!(badges.for_button(&["other.exe".into()], Count, FeishuHint::Dot, flashing, false), None);
        tasks.set_active(Some(7));
        assert!(!tasks.groups()[0].flashing);
        assert_eq!(badges.for_button(&ids, Count, FeishuHint::Dot, false, true), None);
        assert_eq!(badges.for_button(&ids, Count, FeishuHint::None, false, false), None);
    }

    #[test]
    fn only_a_red_cluster_in_the_tray_corner_counts() {
        let mut pixels = [240u8, 110, 35, 255].repeat(24 * 24);
        for i in 0..12 { pixels[i * 4..i * 4 + 4].copy_from_slice(&[46, 45, 235, 255]); }
        assert!(!red_corner(&pixels));
        for i in 18..24 { pixels[i * 4..i * 4 + 4].copy_from_slice(&[46, 45, 235, 255]); }
        assert!(red_corner(&pixels));
    }

    #[test]
    fn a_badge_stays_short() {
        assert_eq!(label(0), None);
        assert_eq!(label(7).as_deref(), Some("7"));
        assert_eq!(label(250).as_deref(), Some("99+"));
    }

    #[test]
    fn reused_windows_ids_do_not_hide_another_apps_notification() {
        let mut b = Badges::default();
        b.update(&[note(7, "mail")]);
        b.saw(&["mail".into()]);
        b.update(&[note(7, "chat")]);
        assert_eq!(b.count(&["chat".into()]), 1);
    }

    #[test]
    fn duplicate_records_and_aliases_do_not_inflate_badges() {
        let mut b = Badges::default();
        b.update(&[note(1, "Mail"), note(1, "MAIL"), note(2, "mail")]);
        assert_eq!(b.count(&["mail".into(), "mail".into()]), 2);
    }

    #[test]
    fn unknown_app_ids_do_not_match_an_empty_window_id() {
        let mut b = Badges::default();
        b.update(&[note(1, ""), note(2, "Mail")]);
        assert_eq!(b.count(&["".into(), "mail".into()]), 1);
        b.saw(&["".into()]);
        assert_eq!(b.count(&["mail".into()]), 1);
    }

    #[test]
    fn refreshing_a_seen_item_retains_its_state_after_a_case_change() {
        let mut b = Badges::default();
        b.update(&[note(1, "Mail")]);
        b.saw(&["mail".into()]);
        let mut changed = note(1, "MAIL");
        changed.title = "Updated".into();
        b.update(&[changed]);
        assert_eq!(b.count(&["mail".into()]), 0);
    }

    #[test]
    fn opening_a_group_only_clears_notifications_for_its_own_ids() {
        let mut b = Badges::default();
        let group = ["client".into(), "client!mail".into()];
        b.update(&[note(1, "client"), note(2, "Client!Mail"), note(3, "other")]);
        assert_eq!(b.count(&group), 2);
        b.saw(&group);
        assert_eq!(b.count(&group), 0);
        assert_eq!(b.count(&["other".into()]), 1);
    }

    #[test]
    fn an_id_can_be_unread_again_after_it_leaves_the_snapshot() {
        let mut b = Badges::default();
        let mail = ["mail".into()];
        b.update(&[note(2, "mail")]);
        b.saw(&mail);
        b.update(&[note(3, "chat")]);
        b.update(&[note(2, "mail"), note(3, "chat")]);
        assert_eq!(b.count(&mail), 1);
    }
}
