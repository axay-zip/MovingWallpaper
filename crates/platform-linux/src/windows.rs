//! From what Sway and Hyprland say about their windows to the engine's list.
//! Titles are never kept.

use engine::pause::{AppWindow, Area};
use serde_json::Value;

/// A display's area and the size its bars leave.
pub type Space = (Area, (i32, i32));

/// What one look finds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub windows: Vec<AppWindow>,
    /// Each display's area, and the same without its bars.
    pub works: Vec<(Area, Area)>,
    pub screens_off: bool,
    /// Has windows that can move without the desktop saying so.
    pub floating: bool,
}

fn whole(v: &Value) -> Option<i32> {
    let n = v
        .as_i64()
        .or_else(|| v.as_f64().map(|f| f.round() as i64))?;
    i32::try_from(n).ok()
}

fn yes(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

fn area((left, top): (i32, i32), (width, height): (i32, i32)) -> Option<Area> {
    (width > 0 && height > 0).then(|| Area {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(height),
    })
}

fn window(area: Area, program: &str, ours: bool) -> AppWindow {
    AppWindow {
        area,
        program: program.into(),
        minimized: false,
        cloaked: false,
        transparent: false,
        ours,
    }
}

/// Stands for whatever hides a whole display.
pub fn cover(display: Area) -> AppWindow {
    window(display, "", false)
}

impl Look {
    /// Displays that are switched off: all of them, or some behind a cover.
    fn screens(&mut self, screens: &[(Area, bool)]) {
        self.screens_off = !screens.is_empty() && screens.iter().all(|(_, on)| !on);
        let off = screens.iter().filter(|(_, on)| !on);
        self.windows.extend(off.map(|(area, _)| cover(*area)));
    }
}

/// `tree`: Sway's answer to `get_tree`. `ours`: the processes of this app.
/// `rooms`: how much space the bars of each display leave.
pub fn sway(tree: &Value, ours: &[i32], rooms: &[Space]) -> Option<Look> {
    let mut look = Look::default();
    let mut screens = Vec::new();
    for output in tree["nodes"].as_array()? {
        // "__i3" holds the windows that are put away.
        if output["type"] != "output" || output["name"] == "__i3" {
            continue;
        }
        let Some(whole) = rect(output) else { continue };
        let power = [&output["power"], &output["dpms"]];
        let on = power.iter().find_map(|v| v.as_bool()).unwrap_or(true);
        screens.push((whole, on));
        let workspaces = list(&output["nodes"]);
        for workspace in workspaces {
            walk(workspace, ours, &mut look);
        }
        let shown = workspaces
            .iter()
            .find(|w| !w["name"].is_null() && w["name"] == output["current_workspace"]);
        // A workspace also leaves out the gaps around its windows, and there
        // the wallpaper shows. Only without gaps it fills the room.
        let work = shown.and_then(rect).filter(|w| {
            let size = (w.right - w.left, w.bottom - w.top);
            rooms.contains(&(whole, size))
        });
        look.works.push((whole, work.unwrap_or(whole)));
    }
    look.screens(&screens);
    Some(look)
}

fn rect(node: &Value) -> Option<Area> {
    let r = &node["rect"];
    area(
        (whole(&r["x"])?, whole(&r["y"])?),
        (whole(&r["width"])?, whole(&r["height"])?),
    )
}

/// Adds the visible windows in a node. Gives the top of the highest one and
/// its program.
fn walk(node: &Value, ours: &[i32], look: &mut Look) -> Option<(i32, String)> {
    if !node["pid"].is_null() {
        if !yes(&node["visible"]) {
            return None;
        }
        let mut area = rect(node)?;
        // The title is not part of a window's own area.
        let title = &node["deco_rect"];
        let tabs = whole(&title["width"]) != Some(area.right - area.left);
        if !tabs {
            area.top -= whole(&title["height"]).unwrap_or(0);
        }
        let x11 = &node["window_properties"]["class"];
        let program = node["app_id"].as_str().or(x11.as_str()).unwrap_or("");
        let pid = whole(&node["pid"]);
        let ours = pid.is_some_and(|pid| ours.contains(&pid));
        look.windows.push(window(area, program, ours));
        look.floating |= node["type"] == "floating_con";
        return Some((area.top, program.into()));
    }
    let mut highest: Option<(i32, String)> = None;
    for child in list(&node["nodes"]) {
        if let Some(found) = walk(child, ours, look)
            && highest.as_ref().is_none_or(|h| found.0 < h.0)
        {
            highest = Some(found);
        }
    }
    for child in list(&node["floating_nodes"]) {
        walk(child, ours, look);
    }
    // The row of tabs belongs to all windows behind it.
    if (node["layout"] == "tabbed" || node["layout"] == "stacked")
        && let (Some(whole), Some((top, program))) = (rect(node), &highest)
        && *top > whole.top
    {
        let tabs = Area {
            bottom: *top,
            ..whole
        };
        look.windows.push(window(tabs, program, false));
    }
    highest
}

/// Hyprland's answers to `monitors` and `clients`. `border`: the width of the
/// line around windows, which it does not count to them.
pub fn hyprland(monitors: &Value, clients: &Value, border: i32, ours: &[i32]) -> Option<Look> {
    let mut look = Look::default();
    let (mut screens, mut shown) = (Vec::new(), Vec::new());
    for m in monitors.as_array()? {
        if yes(&m["disabled"]) {
            continue;
        }
        let scale = m["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
        let units = |v: &Value| Some((v.as_f64()? / scale).round() as i32);
        let mut size = (units(&m["width"])?, units(&m["height"])?);
        if m["transform"].as_i64().unwrap_or(0) % 2 == 1 {
            size = (size.1, size.0);
        }
        let whole_area = area((whole(&m["x"])?, whole(&m["y"])?), size)?;
        screens.push((whole_area, m["dpmsStatus"].as_bool().unwrap_or(true)));
        let bar = |i: usize| whole(&m["reserved"][i]).unwrap_or(0).max(0);
        let work = Area {
            left: whole_area.left + bar(0),
            top: whole_area.top + bar(1),
            right: whole_area.right - bar(2),
            bottom: whole_area.bottom - bar(3),
        };
        let usable = work.left < work.right && work.top < work.bottom;
        look.works
            .push((whole_area, if usable { work } else { whole_area }));
        shown.push(m["activeWorkspace"]["id"].as_i64());
        // 0 when none is open.
        shown.push(m["specialWorkspace"]["id"].as_i64().filter(|id| *id != 0));
    }
    for c in clients.as_array()? {
        let there = c["mapped"].as_bool().unwrap_or(true) && !yes(&c["hidden"]);
        let workspace = c["workspace"]["id"].as_i64();
        let here = workspace.is_some() && shown.contains(&workspace);
        if !there || !(here || yes(&c["pinned"])) {
            continue;
        }
        let pair = |v: &Value| Some((whole(&v[0])?, whole(&v[1])?));
        let (Some(at), Some(size)) = (pair(&c["at"]), pair(&c["size"])) else {
            continue;
        };
        let Some(mut a) = area(at, size) else {
            continue;
        };
        let border = border.clamp(0, 100);
        a = Area {
            left: a.left - border,
            top: a.top - border,
            right: a.right + border,
            bottom: a.bottom + border,
        };
        let names = [&c["class"], &c["initialClass"]];
        let mut names = names.iter().filter_map(|v| v.as_str());
        let program = names.find(|n| !n.is_empty()).unwrap_or("");
        let ours = whole(&c["pid"]).is_some_and(|pid| ours.contains(&pid));
        look.windows.push(window(a, program, ours));
        look.floating |= yes(&c["floating"]);
    }
    look.screens(&screens);
    Some(look)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(left: i32, top: i32, right: i32, bottom: i32) -> Area {
        Area {
            left,
            top,
            right,
            bottom,
        }
    }

    fn r(x: i32, y: i32, width: i32, height: i32) -> Value {
        json!({"x": x, "y": y, "width": width, "height": height})
    }

    fn leaf(app: &str, rect: Value, title: Value, visible: bool) -> Value {
        json!({"type": "con", "pid": 7, "app_id": app, "name": "secret title",
               "rect": rect, "deco_rect": title, "visible": visible,
               "nodes": [], "floating_nodes": []})
    }

    fn tree(workspace: Value, power: bool) -> Value {
        json!({"type": "root", "nodes": [
            {"type": "output", "name": "__i3", "rect": r(0, 0, 800, 600), "nodes": [
                {"type": "workspace", "nodes": [], "floating_nodes": [
                    leaf("away", r(0, 0, 300, 300), r(0, 0, 0, 0), false)]}]},
            {"type": "output", "name": "DP-1", "rect": r(0, 0, 800, 600),
             "current_workspace": "1", "power": power, "nodes": [workspace]}]})
    }

    fn workspace(layout: &str, rect: Value, nodes: Vec<Value>) -> Value {
        json!({"type": "workspace", "name": "1", "layout": layout, "rect": rect,
               "nodes": nodes, "floating_nodes": []})
    }

    const SCREEN: (i32, i32) = (800, 600);

    #[test]
    fn sway_windows_with_their_titles() {
        let nodes = vec![
            leaf("term", r(0, 54, 400, 546), r(0, 0, 400, 24), true),
            leaf("mail", r(400, 30, 400, 570), r(0, 0, 0, 0), true),
        ];
        let t = tree(workspace("splith", r(0, 30, 800, 570), nodes), true);
        let whole = at(0, 0, 800, 600);
        let look = sway(&t, &[], &[(whole, (800, 570))]).unwrap();
        let areas: Vec<Area> = look.windows.iter().map(|w| w.area).collect();
        assert_eq!(areas, [at(0, 30, 400, 600), at(400, 30, 800, 600)]);
        assert_eq!(look.windows[0].program, "term");
        assert_eq!(look.works, [(whole, at(0, 30, 800, 600))]);
        assert!(!look.screens_off && !look.floating);
        assert!(!format!("{look:?}").contains("secret"));
    }

    #[test]
    fn sway_gaps_show_the_wallpaper() {
        let nodes = vec![leaf("term", r(10, 10, 780, 580), r(0, 0, 0, 0), true)];
        let t = tree(workspace("splith", r(10, 10, 780, 580), nodes), true);
        let whole = at(0, 0, 800, 600);
        let look = sway(&t, &[], &[(whole, SCREEN)]).unwrap();
        assert_eq!(look.works, [(whole, whole)]);
        // Nor is anything assumed before the room is known.
        assert_eq!(sway(&t, &[], &[]).unwrap().works, [(whole, whole)]);
    }

    #[test]
    fn sway_tabs_cover_too() {
        let nodes = vec![
            leaf("one", r(0, 24, 800, 576), r(0, 0, 400, 24), false),
            leaf("two", r(0, 24, 800, 576), r(400, 0, 400, 24), true),
        ];
        let t = tree(workspace("tabbed", r(0, 0, 800, 600), nodes), true);
        let look = sway(&t, &[], &[]).unwrap();
        let areas: Vec<Area> = look.windows.iter().map(|w| w.area).collect();
        assert_eq!(areas, [at(0, 24, 800, 600), at(0, 0, 800, 24)]);
        assert!(look.windows.iter().all(|w| w.program == "two"));
    }

    #[test]
    fn sway_floating_and_own_windows() {
        let mut w = workspace("splith", r(0, 0, 800, 600), vec![]);
        let mut f = leaf("x", r(100, 100, 200, 200), r(0, 0, 200, 24), true);
        f["type"] = json!("floating_con");
        f["app_id"] = Value::Null;
        f["window_properties"] = json!({"class": "Gimp"});
        w["floating_nodes"] = json!([f]);
        let look = sway(&tree(w, true), &[7], &[]).unwrap();
        assert!(look.floating && look.windows[0].ours);
        assert_eq!(look.windows[0].program, "Gimp");
        assert_eq!(look.windows[0].area, at(100, 76, 300, 300));
    }

    #[test]
    fn sway_screen_off() {
        let t = tree(workspace("splith", r(0, 0, 800, 600), vec![]), false);
        let look = sway(&t, &[], &[]).unwrap();
        assert!(look.screens_off);
        assert_eq!(look.windows, [cover(at(0, 0, 800, 600))]);
    }

    fn monitor(id: i64, x: i32, special: i64, on: bool) -> Value {
        json!({"id": id, "x": x, "y": 0, "width": 2560, "height": 1440, "scale": 1.6,
               "transform": 0, "reserved": [0, 30, 0, 0], "dpmsStatus": on,
               "activeWorkspace": {"id": id + 1}, "specialWorkspace": {"id": special},
               "disabled": false})
    }

    fn client(class: &str, workspace: i64) -> Value {
        json!({"mapped": true, "hidden": false, "at": [2, 32], "size": [1596, 866],
               "workspace": {"id": workspace}, "floating": false, "pinned": false,
               "class": class, "title": "secret title", "pid": 9})
    }

    #[test]
    fn hyprland_shown_windows_and_bars() {
        let monitors = json!([monitor(0, 0, 0, true)]);
        let clients = json!([client("term", 1), client("elsewhere", 4)]);
        let look = hyprland(&monitors, &clients, 2, &[]).unwrap();
        assert_eq!(look.windows.len(), 1);
        // With its border it fills all but the bar.
        assert_eq!(look.windows[0].area, at(0, 30, 1600, 900));
        assert_eq!(look.works, [(at(0, 0, 1600, 900), at(0, 30, 1600, 900))]);
        assert!(!format!("{look:?}").contains("secret"));
    }

    #[test]
    fn hyprland_special_pinned_and_hidden() {
        let monitors = json!([monitor(0, 0, -98, true)]);
        let (mut pinned, mut hidden) = (client("pinned", 5), client("hidden", 1));
        pinned["pinned"] = json!(true);
        pinned["floating"] = json!(true);
        hidden["hidden"] = json!(true);
        let clients = json!([client("special", -98), pinned, hidden]);
        let look = hyprland(&monitors, &clients, 0, &[9]).unwrap();
        let names: Vec<&str> = look.windows.iter().map(|w| w.program.as_str()).collect();
        assert_eq!(names, ["special", "pinned"]);
        assert!(look.floating && look.windows[0].ours);
    }

    #[test]
    fn hyprland_turned_and_switched_off() {
        let (mut turned, off) = (monitor(0, 0, 0, true), monitor(1, 900, 0, false));
        turned["transform"] = json!(3);
        let look = hyprland(&json!([turned, off]), &json!([]), 0, &[]).unwrap();
        assert_eq!(look.works[0].0, at(0, 0, 900, 1600));
        assert!(!look.screens_off);
        assert_eq!(look.windows, [cover(at(900, 0, 2500, 900))]);
    }

    #[test]
    fn answers_of_another_kind_are_refused() {
        for odd in [json!(null), json!({"error": "x"}), json!("unknown request")] {
            assert_eq!(sway(&odd, &[], &[]), None);
            assert_eq!(hyprland(&odd, &json!([]), 0, &[]), None);
            assert_eq!(hyprland(&json!([]), &odd, 0, &[]), None);
        }
        // Windows without the usual facts are left out, the others stay.
        let clients = json!([{}, 5, {"at": [1], "workspace": {"id": 1}}, client("a", 1)]);
        let look = hyprland(&json!([monitor(0, 0, 0, true)]), &clients, 0, &[]).unwrap();
        assert_eq!(look.windows.len(), 1);
    }
}
