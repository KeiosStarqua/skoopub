//! The tab/group view of a session, and how it prints.

use crate::json::Json;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct SessionView {
    pub(crate) windows: Vec<WindowView>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct WindowView {
    pub(crate) tabs: Vec<TabView>,
    pub(crate) groups: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct TabView {
    pub(crate) group: Option<String>,
    pub(crate) title: String,
    pub(crate) url: String,
}

impl SessionView {
    pub(crate) fn tab_count(&self) -> usize {
        self.windows.iter().map(|window| window.tabs.len()).sum()
    }

    pub(crate) fn group_count(&self) -> usize {
        self.windows.iter().map(|window| window.groups.len()).sum()
    }

    pub(crate) fn render(&self) -> String {
        let mut text = String::new();
        for (index, window) in self.windows.iter().enumerate() {
            text.push_str(&format!(
                "window {}: {} tab(s)\n",
                index + 1,
                window.tabs.len()
            ));
            for tab in &window.tabs {
                let group = tab.group.as_deref().unwrap_or("-");
                text.push_str(&format!("  [{group}] {}\t{}\n", tab.title, tab.url));
            }
            if !window.groups.is_empty() {
                text.push_str(&format!("groups: {}\n", window.groups.join(", ")));
            }
        }
        if self.tab_count() == 0 {
            text.push_str("no open tabs\n");
        }
        text
    }
}

pub(crate) fn session_view(session: &Json) -> SessionView {
    let mut view = SessionView::default();
    let Some(windows) = session.get("windows").and_then(Json::as_array) else {
        return view;
    };
    for window in windows {
        let mut current = WindowView::default();
        // A window's tab groups are `{"id": "<string>", "name": "work", ...}`.
        let mut group_names: Vec<(String, String)> = Vec::new();
        if let Some(groups) = window.get("groups").and_then(Json::as_array) {
            for (index, group) in groups.iter().enumerate() {
                let id = group.get("id").and_then(Json::as_id).unwrap_or_default();
                let name = group
                    .get("name")
                    .or_else(|| group.get("title"))
                    .and_then(Json::as_text)
                    .filter(|name| !name.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("group {}", index + 1));
                group_names.push((id, name.clone()));
                current.groups.push(name);
            }
        }
        if let Some(tabs) = window.get("tabs").and_then(Json::as_array) {
            for tab in tabs {
                let entries = tab.get("entries").and_then(Json::as_array).unwrap_or(&[]);
                let index = tab.get("index").and_then(Json::as_number).unwrap_or(1.0);
                let entry = entries
                    .get((index.max(1.0) as usize).saturating_sub(1))
                    .or_else(|| entries.first());
                let url = entry
                    .and_then(|entry| entry.get("url"))
                    .and_then(Json::as_text)
                    .unwrap_or_default()
                    .to_string();
                if url.is_empty() {
                    continue;
                }
                let title = entry
                    .and_then(|entry| entry.get("title"))
                    .and_then(Json::as_text)
                    .unwrap_or(url.as_str())
                    .to_string();
                let group = tab.get("groupId").and_then(Json::as_id).and_then(|id| {
                    group_names
                        .iter()
                        .find(|(known, _)| *known == id)
                        .map(|(_, name)| name.clone())
                });
                current.tabs.push(TabView { group, title, url });
            }
        }
        view.windows.push(current);
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse_json;

    #[test]
    fn session_view_reads_windows_tabs_and_groups() {
        // Shape taken from a real Firefox 161 session: string group ids, `name`.
        let session = parse_json(
            r#"{"windows":[{"groups":[{"id":"1795765535060-8","name":"work","color":"blue"}],"tabs":[
                {"entries":[{"url":"https://a.example","title":"A"},
                            {"url":"https://a2.example","title":"A2"}],"index":2,"groupId":"1795765535060-8"},
                {"entries":[{"url":"https://b.example","title":"B"}],"index":1}]}]}"#,
        )
        .unwrap();
        let view = session_view(&session);
        assert_eq!(view.windows.len(), 1);
        assert_eq!(view.tab_count(), 2);
        assert_eq!(view.group_count(), 1);
        assert_eq!(view.windows[0].tabs[0].group.as_deref(), Some("work"));
        assert_eq!(view.windows[0].tabs[0].url, "https://a2.example");
        assert_eq!(view.windows[0].tabs[1].group, None);
        assert!(view.render().contains("[work] A2\thttps://a2.example"));
        assert!(view.render().contains("groups: work"));
    }
}
