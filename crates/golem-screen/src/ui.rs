//! Prvky okna přes Windows UI Automation: strom s odkazy `e1…` a akce bez myši, kde to prvek umí.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use uiautomation::core::UICacheRequest;
use uiautomation::patterns::{
    UIExpandCollapsePattern, UIInvokePattern, UIRangeValuePattern, UIScrollItemPattern,
    UISelectionItemPattern, UITogglePattern, UIValuePattern,
};
use uiautomation::types::{
    ControlType, ElementMode, ExpandCollapseState, Handle, TreeScope, UIProperty as P,
};
use uiautomation::{UIAutomation, UIElement};
use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;

use crate::win;

/// Prvek ve výpisu.
#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub r#ref: String,
    pub depth: usize,
    pub role: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub state: Vec<&'static str>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub password: bool,
}

pub struct Ui {
    automation: UIAutomation,
    request: UICacheRequest,
    seen: HashMap<isize, Known>,
    next: u32,
}

/// Prvky jednoho okna. Prvek si svůj odkaz drží i mezi výpisy, takže je vidět, co se změnilo.
#[derive(Default)]
struct Known {
    elements: HashMap<String, UIElement>,
    refs: HashMap<Vec<i32>, String>,
}

/// Víc prvků si okno nepamatuje (dlouhé seznamy), pak se odkazy vydají znovu.
const MAX_KNOWN: usize = 5000;

/// Prvek poslaný do pracovního vlákna. Objekty COM vznikají v MTA, kde je smí volat každé vlákno.
struct Shipped<T>(T);
// SAFETY: viz výše; `UIAutomation::new` inicializuje COM jako COINIT_MULTITHREADED.
unsafe impl<T> Send for Shipped<T> {}

/// Akce prvku čeká, až ji program zpracuje, a u dialogu to může trvat do jeho zavření. Po limitu
/// se proto pokračuje a akce doběhne sama.
fn act<T: 'static>(
    element: T,
    f: impl FnOnce(T) -> uiautomation::Result<()> + Send + 'static,
) -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    let shipped = Shipped(element);
    std::thread::spawn(move || {
        let s = shipped;
        let _ = tx.send(f(s.0).map_err(|e| e.to_string()));
    });
    match rx.recv_timeout(Duration::from_secs(3)) {
        Ok(Err(e)) => bail!("{e}"),
        _ => Ok(()),
    }
}

const ROLES: &[(ControlType, &str)] = &[
    (ControlType::Button, "tlačítko"),
    (ControlType::SplitButton, "tlačítko s nabídkou"),
    (ControlType::CheckBox, "zaškrtávátko"),
    (ControlType::RadioButton, "přepínač"),
    (ControlType::ComboBox, "výběr"),
    (ControlType::Edit, "pole"),
    (ControlType::Document, "dokument"),
    (ControlType::Hyperlink, "odkaz"),
    (ControlType::ListItem, "položka"),
    (ControlType::TreeItem, "položka stromu"),
    (ControlType::DataItem, "řádek"),
    (ControlType::MenuItem, "nabídka"),
    (ControlType::TabItem, "karta"),
    (ControlType::Slider, "posuvník"),
    (ControlType::Spinner, "číselník"),
    (ControlType::Text, "text"),
    (ControlType::Image, "obrázek"),
    (ControlType::Header, "záhlaví"),
    (ControlType::HeaderItem, "sloupec"),
    (ControlType::List, "seznam"),
    (ControlType::Tree, "strom"),
    (ControlType::Table, "tabulka"),
    (ControlType::DataGrid, "tabulka"),
    (ControlType::Menu, "nabídky"),
    (ControlType::MenuBar, "lišta nabídek"),
    (ControlType::ToolBar, "lišta nástrojů"),
    (ControlType::StatusBar, "stavový řádek"),
    (ControlType::Tab, "karty"),
    (ControlType::Window, "okno"),
    (ControlType::ProgressBar, "průběh"),
];

fn role(t: ControlType) -> &'static str {
    ROLES
        .iter()
        .find(|(c, _)| *c == t)
        .map_or("skupina", |(_, n)| n)
}

/// Samy o sobě nic neříkají, vypíšou se jen se jménem.
fn is_container(role: &str) -> bool {
    [
        "skupina",
        "seznam",
        "strom",
        "tabulka",
        "lišta nabídek",
        "lišta nástrojů",
        "nabídky",
        "karty",
        "stavový řádek",
        "záhlaví",
        "obrázek",
        "text",
        "okno",
    ]
    .contains(&role)
}

fn clip(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max {
        s
    } else {
        s.chars().take(max).chain(['…']).collect()
    }
}

struct Walk<'a> {
    find: Option<String>,
    max: usize,
    items: Vec<Item>,
    known: &'a mut Known,
    more: usize,
    next: &'a mut u32,
}

impl Walk<'_> {
    fn node(&mut self, e: &UIElement, depth: usize, parent: &str) {
        // titulek okna: minimalizace a zavření nejsou obsah
        if matches!(e.get_cached_control_type(), Ok(ControlType::TitleBar)) {
            return;
        }
        let flag = |p| {
            e.get_cached_property_value(p)
                .ok()
                .and_then(|v| TryInto::<bool>::try_into(v).ok())
                .unwrap_or(false)
        };
        let number = |p| {
            e.get_cached_property_value(p)
                .ok()
                .and_then(|v| TryInto::<i32>::try_into(v).ok())
        };
        let role = e.get_cached_control_type().map_or("skupina", role);
        let name = clip(&e.get_cached_name().unwrap_or_default(), 200);
        let password = e.is_cached_password().unwrap_or(false);
        let hidden = e.is_cached_offscreen().unwrap_or(false);
        let value = if password || !flag(P::IsValuePatternAvailable) {
            String::new()
        } else {
            let v = e
                .get_cached_property_value(P::ValueValue)
                .ok()
                .and_then(|v| v.get_string().ok())
                .unwrap_or_default();
            clip(&v, 300)
        };
        let echo = name == parent && ["text", "obrázek"].contains(&role);
        let boring = (name.is_empty() && value.is_empty() && is_container(role))
            || echo
            || role == "okno" && depth == 0;
        let children = e.get_cached_children().unwrap_or_default();
        // položka, která jen obaluje stejnojmenné tlačítko
        let wrapper = role == "položka"
            && matches!(&children[..], [c] if c.get_cached_name().is_ok_and(|n| clip(&n, 200) == name) && matches!(c.get_cached_control_type(), Ok(ControlType::Button)));
        let boring = boring || wrapper;
        let wanted = match &self.find {
            Some(f) => name.to_lowercase().contains(f) || value.to_lowercase().contains(f),
            None => !hidden,
        };
        let mut below = depth;
        if !boring && wanted {
            if self.items.len() < self.max {
                let mut state = vec![];
                if !e.is_cached_enabled().unwrap_or(true) {
                    state.push("nedostupné");
                }
                if e.has_cached_keyboard_focus().unwrap_or(false) {
                    state.push("kurzor");
                }
                if flag(P::IsTogglePatternAvailable) {
                    let on = number(P::ToggleToggleState) == Some(1);
                    state.push(match (role, on) {
                        ("zaškrtávátko", true) => "zaškrtnuté",
                        ("zaškrtávátko", false) => "nezaškrtnuté",
                        (_, true) => "zapnuté",
                        (_, false) => "vypnuté",
                    });
                }
                if flag(P::IsSelectionItemPatternAvailable) && flag(P::SelectionItemIsSelected) {
                    state.push("vybrané");
                }
                match number(P::ExpandCollapseExpandCollapseState)
                    .filter(|_| flag(P::IsExpandCollapsePatternAvailable))
                {
                    Some(0) => state.push("sbalené"),
                    Some(1) => state.push("rozbalené"),
                    _ => {}
                }
                if hidden {
                    state.push("mimo výřez");
                }
                let next = &mut self.next;
                let mut fresh = || {
                    **next += 1;
                    format!("e{next}")
                };
                let id = match e.get_runtime_id() {
                    Ok(key) if !key.is_empty() => {
                        self.known.refs.entry(key).or_insert_with(fresh).clone()
                    }
                    _ => fresh(),
                };
                self.known.elements.insert(id.clone(), e.clone());
                let value = if value == name { String::new() } else { value };
                self.items.push(Item {
                    r#ref: id,
                    depth,
                    role,
                    name: name.clone(),
                    value,
                    state,
                    password,
                });
                below += 1;
            } else {
                self.more += 1;
            }
        }
        for child in children {
            self.node(&child, below, if name.is_empty() { parent } else { &name });
        }
    }
}

pub struct Look {
    pub items: Vec<Item>,
    pub more: usize,
}

impl Ui {
    pub fn new() -> Result<Self> {
        let automation = UIAutomation::new()?;
        let request = automation.create_cache_request()?;
        request.set_tree_scope(TreeScope::Subtree)?;
        request.set_element_mode(ElementMode::Full)?;
        request.set_tree_filter(automation.get_control_view_condition()?)?;
        for p in [
            P::Name,
            P::ControlType,
            P::IsPassword,
            P::IsOffscreen,
            P::IsEnabled,
            P::HasKeyboardFocus,
            P::IsValuePatternAvailable,
            P::ValueValue,
            P::IsTogglePatternAvailable,
            P::ToggleToggleState,
            P::IsSelectionItemPatternAvailable,
            P::SelectionItemIsSelected,
            P::IsExpandCollapsePatternAvailable,
            P::ExpandCollapseExpandCollapseState,
        ] {
            request.add_property(p)?;
        }
        Ok(Self {
            automation,
            request,
            seen: HashMap::new(),
            next: 0,
        })
    }

    /// Výpis prvků okna.
    pub fn look(&mut self, hwnd: isize, find: Option<&str>, max: usize) -> Result<Look> {
        let root = self
            .automation
            .element_from_handle_build_cache(Handle::from(hwnd), &self.request)
            .context("okno neodpovídá")?;
        self.seen
            .retain(|h, k| win::exists(*h) && k.elements.len() < MAX_KNOWN);
        let mut w = Walk {
            find: find
                .map(str::trim)
                .filter(|f| !f.is_empty())
                .map(str::to_lowercase),
            max,
            items: vec![],
            known: self.seen.entry(hwnd).or_default(),
            more: 0,
            next: &mut self.next,
        };
        w.node(&root, 0, "");
        Ok(Look {
            items: w.items,
            more: w.more,
        })
    }

    fn element(&self, hwnd: isize, r: &str) -> Result<UIElement> {
        self.seen
            .get(&hwnd)
            .and_then(|k| k.elements.get(r))
            .cloned()
            .with_context(|| format!("odkaz {r} v tomhle okně není, podívej se na okno znovu"))
    }

    /// Po výběru z rozbalené nabídky ji zavře, jak by to udělalo kliknutí.
    fn close_choice(&self, item: &UIElement) {
        let Ok(walker) = self.automation.get_control_view_walker() else {
            return;
        };
        let mut e = item.clone();
        for _ in 0..3 {
            let Ok(parent) = walker.get_parent(&e) else {
                return;
            };
            if matches!(parent.get_control_type(), Ok(ControlType::ComboBox)) {
                if let Ok(p) = parent.get_pattern::<UIExpandCollapsePattern>() {
                    let _ = act(p, |p| p.collapse());
                }
                return;
            }
            e = parent;
        }
    }

    fn middle(&self, e: &UIElement) -> Result<(i32, i32)> {
        if let Ok(p) = e.get_pattern::<UIScrollItemPattern>() {
            let _ = p.scroll_into_view();
        }
        if let Ok(Some(p)) = e.get_clickable_point() {
            return Ok((p.get_x(), p.get_y()));
        }
        let r = e.get_bounding_rectangle()?;
        ensure!(r.get_width() > 0 && r.get_height() > 0, "prvek není vidět");
        Ok((
            r.get_left() + r.get_width() / 2,
            r.get_top() + r.get_height() / 2,
        ))
    }

    /// Klik na prvek. Kde to jde, provede se akce prvku bez pohybu myší.
    pub fn click(&self, hwnd: isize, r: &str, right: bool, double: bool) -> Result<&'static str> {
        let e = self.element(hwnd, r)?;
        ensure!(
            e.is_enabled()
                .context("prvek už v okně není, podívej se na okno znovu")?,
            "prvek je vypnutý"
        );
        if !right && !double {
            // položky se vybírají: jejich „výchozí akce“ bývá dvojklik a ten propadne i pod nabídku
            let choice = [
                ControlType::ListItem,
                ControlType::TabItem,
                ControlType::RadioButton,
                ControlType::TreeItem,
                ControlType::DataItem,
            ];
            if e.get_control_type().is_ok_and(|t| choice.contains(&t))
                && let Ok(p) = e.get_pattern::<UISelectionItemPattern>()
            {
                act(p, |p| p.select())?;
                self.close_choice(&e);
                return Ok("vybráno");
            }
            if let Ok(h) = e.get_native_window_handle()
                && win::push_button(h.into())
            {
                return Ok("zmáčknuto");
            }
            if let Ok(p) = e.get_pattern::<UIInvokePattern>() {
                return act(p, |p| p.invoke()).map(|()| "zmáčknuto");
            }
            if let Ok(p) = e.get_pattern::<UITogglePattern>() {
                return act(p, |p| p.toggle()).map(|()| "přepnuto");
            }
            if let Ok(p) = e.get_pattern::<UISelectionItemPattern>() {
                return act(p, |p| p.select()).map(|()| "vybráno");
            }
            if let Ok(p) = e.get_pattern::<UIExpandCollapsePattern>() {
                let open = matches!(p.get_state(), Ok(ExpandCollapseState::Expanded));
                act(p, move |p| if open { p.collapse() } else { p.expand() })?;
                return Ok(if open { "sbaleno" } else { "rozbaleno" });
            }
        }
        win::focus(hwnd)?;
        let (x, y) = self.middle(&e)?;
        win::click(hwnd, x, y, right, double)?;
        Ok("kliknuto myší")
    }

    /// Napíše text do pole (nebo tam, kde je kurzor). Do polí na heslo nikdy.
    ///
    /// Bez `append` se obsah pole přepíše. Víceřádkový text se bez výslovného `append: false` jen
    /// doplní na konec, aby se nesmazal rozepsaný dokument.
    pub fn type_text(
        &self,
        hwnd: isize,
        r: Option<&str>,
        text: &str,
        append: Option<bool>,
        enter: bool,
    ) -> Result<&'static str> {
        const SECRET: &str = "do pole na heslo nepíšu, vyplní ho uživatel";
        let mut how = "napsáno";
        let mut typed = false;
        let mut clear = append == Some(false);
        if let Some(r) = r {
            let e = self.element(hwnd, r)?;
            ensure!(
                !e.is_password()
                    .context("prvek už v okně není, podívej se na okno znovu")?,
                SECRET
            );
            ensure!(e.is_enabled()?, "pole je vypnuté");
            if let (Ok(p), Ok(n)) = (
                e.get_pattern::<UIRangeValuePattern>(),
                text.trim().replace(',', ".").parse::<f64>(),
            ) && matches!(
                e.get_control_type(),
                Ok(ControlType::Slider | ControlType::Spinner)
            ) {
                let (min, max) = (p.get_minimum()?, p.get_maximum()?);
                ensure!(
                    (min..=max).contains(&n),
                    "hodnota musí být od {min} do {max}"
                );
                p.set_value(n)?;
                return Ok("nastaveno");
            }
            let value = e.get_pattern::<UIValuePattern>().ok();
            let old = value
                .as_ref()
                .and_then(|p| p.get_value().ok())
                .unwrap_or_default();
            let document = matches!(e.get_control_type(), Ok(ControlType::Document))
                || old.trim_end().contains(['\n', '\r']);
            clear |= append.is_none() && !document;
            how = match (clear, old.is_empty()) {
                (_, true) => "vyplněno",
                (true, false) => "obsah přepsán",
                (false, false) => "připsáno na konec",
            };
            // prázdné nebo přepisované pole: vložit hodnotu rovnou
            if let Some(p) = value
                && !p.is_readonly().unwrap_or(true)
                && (clear || old.is_empty())
                && p.set_value(text).is_ok()
                && p.get_value().is_ok_and(|v| {
                    v.replace("\r\n", "\n").replace('\r', "\n").trim_end()
                        == text.replace("\r\n", "\n").trim_end()
                })
            {
                typed = true;
            }
            if !typed || enter {
                win::focus(hwnd)?;
                if e.set_focus().is_err() {
                    let (x, y) = self.middle(&e)?;
                    win::click(hwnd, x, y, false, false)?;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
        } else {
            win::focus(hwnd)?;
        }
        if !typed || enter {
            // kurzor mohl skončit jinde: rozhoduje, co je opravdu vybrané
            if let Ok(f) = self.automation.get_focused_element() {
                ensure!(!f.is_password().unwrap_or(false), SECRET);
            }
        }
        if !typed {
            if clear {
                win::press(hwnd, &[kb::VK_CONTROL, u16::from(b'A')])?;
                win::press(hwnd, &[kb::VK_DELETE])?;
            } else if r.is_some() {
                win::press(hwnd, &[kb::VK_CONTROL, kb::VK_END])?;
            }
            win::type_text(hwnd, text)?;
        }
        if enter {
            win::press(hwnd, &[kb::VK_RETURN])?;
        }
        Ok(how)
    }

    /// Střed prvku pro kolečko a tažení.
    pub fn point(&self, hwnd: isize, r: &str) -> Result<(i32, i32)> {
        self.middle(&self.element(hwnd, r)?)
    }
}
