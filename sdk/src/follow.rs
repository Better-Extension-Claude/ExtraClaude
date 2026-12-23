//! Suivi image par image de la mise en page de Claude, commun à toutes les fenêtres posées
//! dessus (le puzzle d'ExtraClaude, GitPush, `claude-band::composer::track`).
//!
//! Claude (Chromium) n'annonce la position de ses éléments qu'avec un gros retard quand ils
//! bougent (jusqu'à ~500 ms, mesuré) : la relire plus souvent ne sert à rien. On **calcule** donc
//! la mise en page avec les règles de Claude :
//! - fenêtre déplacée ou redimensionnée : son cadre, connu tout de suite ;
//! - bord de la barre latérale ou du panneau de droite glissé : la souris, bornée par les
//!   largeurs que Claude autorise (ses poignées les annoncent) ;
//! - un panneau de droite redimensionnable garde sa proportion de la place ; un panneau sans
//!   poignée garde sa largeur.
//!
//! La mesure de Claude reprend la main une fois à jour. Tout autre changement (panneau ouvert ou
//! fermé…) se fait en glissant ([`GLIDE_MS`]), jamais d'un coup.

use std::time::{Duration, Instant};

/// Au-delà de ce délai sans changement, une position annoncée par Claude est à jour.
pub const STALE_MS: u64 = 700;
/// Durée du glissement vers une nouvelle place.
pub const GLIDE_MS: f32 = 90.0;
/// Bord de la fenêtre de Claude, de chaque côté.
const BORDER: i32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Cadre visible de la fenêtre de Claude.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Mise en page de Claude, en pixels écran.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Layout {
    pub claude: isize,
    pub window: Frame,
    pub scale: f32,
    /// Largeur de la barre latérale (0 : repliée), et celles que Claude autorise.
    pub sidebar: i32,
    pub sidebar_range: Option<(i32, i32)>,
    /// Largeur du panneau de droite (0 : fermé).
    pub panel: i32,
    /// Part de la place que ce panneau occupe quand rien ne le limite. 0 : largeur fixe.
    pub share: f32,
    /// Largeurs minimales du panneau et de la discussion.
    pub panel_min: i32,
    pub chat_min: i32,
    /// Haut de la discussion (sous l'en-tête), depuis le haut de la fenêtre.
    pub top: i32,
}

impl Layout {
    /// Bord gauche de la discussion : bord droit de la barre latérale.
    pub fn chat_left(&self) -> i32 {
        self.window.x + BORDER + self.sidebar
    }

    /// Bord droit de la discussion : bord gauche du panneau, ou de la fenêtre.
    pub fn chat_right(&self) -> i32 {
        self.window.x + self.window.w - BORDER - self.panel
    }

    fn room(&self) -> i32 {
        self.window.w - 2 * BORDER - self.sidebar
    }

    fn px(&self, css: f32) -> i32 {
        (css * self.scale.max(0.5)).round() as i32
    }

    fn clamp_panel(&self, width: i32) -> i32 {
        width.min(self.room() - self.chat_min).max(self.panel_min)
    }

    /// La place a changé : le panneau garde sa proportion, dans ses limites.
    fn settle_panel(&mut self) {
        if self.panel > 0 && self.share > 0.0 {
            self.panel = self.clamp_panel((self.share * self.room() as f32).round() as i32);
        }
    }

    /// Même mise en page dans une fenêtre déplacée ou redimensionnée.
    pub fn in_window(mut self, window: Frame) -> Layout {
        self.window = window;
        self.settle_panel();
        self
    }

    fn with_sidebar(mut self, width: i32) -> Layout {
        self.sidebar = width;
        self.settle_panel();
        self
    }

    /// À quelques pixels près, la même (arrondis de Claude).
    pub fn is_close(&self, o: &Layout) -> bool {
        self.claude == o.claude
            && self.window == o.window
            && (self.sidebar - o.sidebar).abs() <= 1
            && (self.panel - o.panel).abs() <= 1
            && (self.top - o.top).abs() <= 1
    }

    /// Entre `self` et `to`, à `t` (0 à 1) du chemin.
    fn between(&self, to: &Layout, t: f32) -> Layout {
        let mix = |a: i32, b: i32| a + ((b - a) as f32 * t).round() as i32;
        Layout { sidebar: mix(self.sidebar, to.sidebar), panel: mix(self.panel, to.panel), top: mix(self.top, to.top), ..*to }
    }
}

/// Avancement d'un glissement : rapide au début, puis freine. `None` : arrivé.
pub fn glide(since: Instant) -> Option<f32> {
    let t = since.elapsed().as_secs_f32() * 1000.0 / GLIDE_MS;
    (t < 1.0).then(|| 1.0 - (1.0 - t).powi(3))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Sidebar,
    Panel,
}

/// Un glisser en cours, depuis l'appui sur le bouton gauche.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    start: Layout,
    cursor: Point,
    grab: Option<Grab>,
    engaged: bool,
}

impl Drag {
    pub fn new(cursor: Point, start: Layout) -> Drag {
        let reach = start.px(10.0);
        let near = |x: i32| (cursor.x - x).abs() <= reach;
        let inside = cursor.y >= start.window.y && cursor.y <= start.window.y + start.window.h;
        let grab = if !inside {
            None
        } else if start.sidebar > 0 && start.sidebar_range.is_some() && near(start.chat_left()) {
            Some(Grab::Sidebar)
        } else if start.share > 0.0 && near(start.chat_right()) {
            Some(Grab::Panel)
        } else {
            None
        };
        Drag { start, cursor, grab, engaged: false }
    }

    /// Mise en page à cette image, ou `None` si ce glisser ne la change pas (texte sélectionné,
    /// barre de défilement…). `is_folded` : Claude annonce sa barre latérale repliée.
    pub fn layout(&mut self, cursor: Point, is_resize_cursor: bool, window: Frame, is_folded: bool) -> Option<Layout> {
        if window != self.start.window {
            self.engaged = true;
            return Some(self.start.in_window(window));
        }
        let dx = cursor.x - self.cursor.x;
        if !self.engaged {
            if self.grab.is_none() || dx.abs() <= 1 || !is_resize_cursor {
                return None;
            }
            self.engaged = true;
        }
        let l = self.start;
        Some(match self.grab {
            Some(Grab::Sidebar) => {
                let (min, max) = l.sidebar_range.unwrap_or((l.sidebar, l.sidebar));
                l.with_sidebar(if is_folded { 0 } else { (l.sidebar + dx).clamp(min, max.max(min)) })
            }
            Some(Grab::Panel) => {
                let panel = l.clamp_panel(l.panel - dx);
                Layout { panel, share: panel as f32 / l.room().max(1) as f32, ..l }
            }
            None => l,
        })
    }
}

/// Pointeur de la souris à l'écran, et s'il a une forme de redimensionnement (ni flèche, ni
/// main, ni curseur de texte).
pub fn pointer() -> (Point, bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorInfo, LoadCursorW, CURSORINFO, IDC_ARROW, IDC_HAND, IDC_IBEAM};
    let usual = unsafe { [IDC_ARROW, IDC_HAND, IDC_IBEAM].map(|c| LoadCursorW(std::ptr::null_mut(), c) as isize) };
    let mut c: CURSORINFO = unsafe { std::mem::zeroed() };
    c.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
    unsafe { GetCursorInfo(&mut c) };
    (Point { x: c.ptScreenPos.x, y: c.ptScreenPos.y }, !usual.contains(&(c.hCursor as isize)))
}

/// Le bouton gauche de la souris est-il enfoncé ?
pub fn is_mouse_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    unsafe { GetAsyncKeyState(VK_LBUTTON as i32) as u16 & 0x8000 != 0 }
}

/// Attend l'image suivante affichée à l'écran (pause de 8 ms sans composition).
pub fn next_frame() {
    if unsafe { windows_sys::Win32::Graphics::Dwm::DwmFlush() } != 0 {
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// Cadre visible de la fenêtre (sans la bordure invisible de Windows).
pub fn window_frame(hwnd: isize) -> Option<Frame> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS};
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let size = std::mem::size_of::<RECT>() as u32;
    let ok = unsafe { DwmGetWindowAttribute(hwnd as _, DWMWA_EXTENDED_FRAME_BOUNDS as _, &mut r as *mut RECT as *mut _, size) };
    (ok == 0).then_some(Frame { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top })
}

// ------------------------------------------------------------------ mesure

/// Lit la mise en page de Claude par UI Automation. À créer et utiliser sur un même fil.
pub struct Reader {
    uia: windows::Win32::UI::Accessibility::IUIAutomation,
    claude: isize,
    /// Le groupe « Session » : la discussion, de la barre latérale au panneau de droite.
    chat: Option<windows::Win32::UI::Accessibility::IUIAutomationElement>,
    /// La poignée de la barre latérale, qui annonce ses largeurs minimale et maximale.
    handle: Option<windows::Win32::UI::Accessibility::IUIAutomationElement>,
    searched: Option<Instant>,
    /// La poignée du panneau de droite, s'il en a une, et la largeur de celui qui n'en a pas (pour ne
    /// pas la chercher sans fin).
    panel_handle: Option<windows::Win32::UI::Accessibility::IUIAutomationElement>,
    without_handle: i32,
    share: Option<f32>,
    /// Dernières limites annoncées (repliée, la barre n'annonce plus son minimum), et quand.
    range: Option<(i32, i32)>,
    ranged: Option<Instant>,
}

impl Reader {
    pub fn new() -> Option<Reader> {
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
        use windows::Win32::UI::Accessibility::CUIAutomation;
        let uia = unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?
        };
        Some(Reader { uia, claude: 0, chat: None, handle: None, panel_handle: None, without_handle: 0, searched: None, share: None, range: None, ranged: None })
    }

    fn search(&mut self, claude: isize) {
        use windows::core::{BSTR, VARIANT};
        use windows::Win32::UI::Accessibility::{
            TreeScope_Descendants, UIA_ControlTypePropertyId, UIA_GroupControlTypeId, UIA_NamePropertyId, UIA_ThumbControlTypeId,
        };
        self.searched = Some(Instant::now());
        self.claude = claude;
        let found = || -> windows::core::Result<_> {
            unsafe {
                let root = self.uia.ElementFromHandle(windows::Win32::Foundation::HWND(claude as _))?;
                let kind = |id: i32| self.uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(id));
                let name = self.uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from("Session")))?;
                let chat = self.uia.CreateAndCondition(&kind(UIA_GroupControlTypeId.0)?, &name)?;
                let chat = root.FindFirst(TreeScope_Descendants, &chat).ok();
                // La barre latérale compte en pixels (plus de 100) ; les panneaux, en pour cent.
                let mut handle = None;
                let mut panel = None;
                let right = chat.as_ref().and_then(|e| e.CurrentBoundingRectangle().ok()).map(|r| r.right);
                let all = root.FindAll(TreeScope_Descendants, &kind(UIA_ThumbControlTypeId.0)?)?;
                for i in 0..all.Length()? {
                    let e = all.GetElement(i)?;
                    let Some((_, _, max)) = range_of(&e) else { continue };
                    let r = e.CurrentBoundingRectangle()?;
                    if max > 100.0 {
                        handle = Some(e);
                    } else if right.is_some_and(|x| (r.left - x).abs() <= 12 && r.bottom - r.top > 200) {
                        panel = Some(e);
                    }
                }
                Ok((chat, handle, panel))
            }
        };
        (self.chat, self.handle, self.panel_handle) = found().unwrap_or((None, None, None));
    }

    /// Mise en page annoncée par Claude (en retard tant qu'elle bouge).
    pub fn read(&mut self, claude: isize, window: Frame, scale: f32) -> Option<Layout> {
        let rect = |e: &Option<windows::Win32::UI::Accessibility::IUIAutomationElement>| {
            let r = unsafe { e.as_ref()?.CurrentBoundingRectangle() }.ok()?;
            (r.right - r.left > 100 && r.bottom - r.top > 100).then_some(r)
        };
        let known = self.claude == claude && rect(&self.chat).is_some();
        if (!known || self.handle.is_none()) && self.searched.map_or(true, |t| t.elapsed() > Duration::from_secs(1)) {
            self.search(claude);
        }
        let r = rect(&self.chat)?;
        let sidebar = r.left - window.x - BORDER;
        let gap = window.x + window.w - BORDER - r.right;
        let mut l = Layout { claude, window, scale, sidebar: if sidebar > (40.0 * scale) as i32 { sidebar } else { 0 }, top: r.top - window.y, ..Default::default() };
        l.panel = if gap > (40.0 * scale) as i32 { gap } else { 0 };
        if self.range.is_none() || self.ranged.map_or(true, |t| t.elapsed() > Duration::from_millis(500)) {
            self.ranged = Some(Instant::now());
            let now = self.handle.as_ref().and_then(range_of).filter(|(_, min, _)| *min > 0.0);
            self.range = now.map(|(_, min, max)| (l.px(min), l.px(max))).or(self.range);
        }
        l.sidebar_range = self.range;
        if l.panel == 0 {
            self.share = None;
            self.panel_handle = None;
            self.without_handle = 0;
            return Some(l);
        }
        let near = |e: &windows::Win32::UI::Accessibility::IUIAutomationElement| {
            unsafe { e.CurrentBoundingRectangle() }.is_ok_and(|h| h.bottom > h.top && (h.left - r.right).abs() <= 12)
        };
        if !self.panel_handle.as_ref().is_some_and(near) {
            self.panel_handle = None;
            self.share = None;
            if self.without_handle != l.panel && self.searched.map_or(true, |t| t.elapsed() > Duration::from_millis(150)) {
                self.search(claude);
                self.without_handle = if self.panel_handle.is_some() { 0 } else { l.panel };
            }
        }
        // Ses limites, en pour cent arrondis : ce sont des largeurs rondes, qu'on retrouve.
        if let Some((_, min, max)) = self.panel_handle.as_ref().and_then(range_of) {
            let room = l.room().max(1) as f32;
            l.chat_min = l.px(round_width(room * min / 100.0 / scale, room / 200.0 / scale));
            l.panel_min = l.px(round_width(room * (100.0 - max) / 100.0 / scale, room / 200.0 / scale));
            // À sa largeur minimale, le panneau cache sa vraie part : on garde celle d'avant.
            let share = l.panel as f32 / room;
            if l.panel > l.panel_min + 3 || self.share.is_none_or(|s| s > share) {
                self.share = Some(share);
            }
            l.share = self.share.unwrap_or(share);
        }
        Some(l)
    }

    fn is_folded(&self, window: Frame, scale: f32) -> bool {
        let left = self.chat.as_ref().and_then(|e| unsafe { e.CurrentBoundingRectangle() }.ok()).map(|r| r.left);
        left.is_some_and(|x| x - window.x < (40.0 * scale) as i32)
    }
}

/// La largeur ronde (multiple de 20) la plus proche de `w`, si l'arrondi de Claude l'explique.
fn round_width(w: f32, tolerance: f32) -> f32 {
    let round = (w / 20.0).round() * 20.0;
    if (round - w).abs() <= tolerance + 1.0 { round } else { w }
}

/// Valeur, minimum et maximum annoncés par une poignée de redimensionnement.
fn range_of(e: &windows::Win32::UI::Accessibility::IUIAutomationElement) -> Option<(f32, f32, f32)> {
    use windows::Win32::UI::Accessibility::{IUIAutomationRangeValuePattern, UIA_RangeValuePatternId};
    unsafe {
        let p: IUIAutomationRangeValuePattern = e.GetCurrentPatternAs(UIA_RangeValuePatternId).ok()?;
        Some((p.CurrentValue().ok()? as f32, p.CurrentMinimum().ok()? as f32, p.CurrentMaximum().ok()? as f32))
    }
}

// ------------------------------------------------------------------ suivi

/// Suit la mise en page de Claude sur ce fil, sans fin. `f(mise_en_page, bouge)` est appelée à
/// chaque changement : à chaque image pendant un glisser ou un glissement (`bouge` vrai), puis une
/// dernière fois au repos. `None` : Claude fermé, réduit, ou discussion introuvable. `idle` est
/// appelée une dizaine de fois par seconde au repos (autres mesures sur le même fil) ; vrai :
/// les positions qu'annonce Claude sont à jour.
pub fn run(mut f: impl FnMut(Option<Layout>, bool), mut idle: impl FnMut(Option<Layout>, bool)) {
    use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;
    let Some(mut reader) = Reader::new() else { return };
    let mut current: Option<Layout> = None;
    // Juste après un mouvement, la mesure date : la mise en page calculée tient jusque-là.
    let mut hold: Option<Instant> = None;
    // Dernière mesure différente de la précédente : après un mouvement, une mesure neuve et stable
    // est la bonne, inutile d'attendre plus.
    let mut news: Option<(Layout, Instant)> = None;
    let mut looked = Instant::now() - Duration::from_secs(10);
    let mut hwnd = 0isize;
    let mut eager: Option<Instant> = None;
    loop {
        if looked.elapsed() > Duration::from_secs(1) || window_frame(hwnd).is_none() {
            looked = Instant::now();
            hwnd = crate::claude::window() as isize;
        }
        let window = (hwnd != 0 && unsafe { IsIconic(hwnd as _) } == 0).then(|| window_frame(hwnd)).flatten();
        let Some(window) = window else {
            if current.take().is_some() {
                f(None, false);
            }
            idle(None, true);
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let scale = (unsafe { GetDpiForWindow(hwnd as _) } as f32 / 96.0).max(1.0);
        let measured = reader.read(hwnd, window, scale);
        if let Some(m) = measured {
            if news.is_none_or(|(n, _)| (n.sidebar, n.panel, n.top, n.window) != (m.sidebar, m.panel, m.top, m.window)) {
                news = Some((m, Instant::now()));
            }
        }
        match (current, measured) {
            // Fenêtre changée sans la souris (agrandie, ancrée…) : calculée tout de suite.
            (Some(c), _) if c.claude == hwnd && c.scale == scale && c.window != window => {
                let next = c.in_window(window);
                current = Some(next);
                hold = Some(Instant::now() + Duration::from_millis(STALE_MS));
                news = measured.map(|m| (m, Instant::now()));
                eager = Some(Instant::now() + Duration::from_millis(STALE_MS));
                f(current, false);
            }
            (Some(c), Some(m)) if c.claude == hwnd && c.scale == scale => {
                let is_late = hold.is_some_and(|until| {
                    let start = until - Duration::from_millis(STALE_MS);
                    let is_fresh = news.is_some_and(|(_, t)| t > start + Duration::from_millis(5) && t.elapsed() > Duration::from_millis(60));
                    Instant::now() < until && !is_fresh
                }) && !c.is_close(&m);

                if !is_late {
                    hold = None;
                    if c.is_close(&m) {
                        // Seules les limites ont pu changer : rien ne bouge à l'écran.
                        current = Some(Layout { sidebar: c.sidebar, panel: c.panel, top: c.top, ..m });
                    } else {
                        let since = Instant::now();
                        while let Some(t) = glide(since) {
                            if is_mouse_down() || window_frame(hwnd) != Some(window) {
                                break;
                            }
                            f(Some(c.between(&m, t)), true);
                            std::thread::sleep(Duration::from_millis(7));
                        }
                        current = Some(m);
                        f(current, false);
                    }
                }
            }
            (_, Some(m)) => {
                current = Some(m);
                hold = None;
                f(current, false);
            }
            (Some(_), None) if hold.is_none() => {
                current = None;
                f(None, false);
            }
            _ => {}
        }
        idle(current, hold.is_none());
        // Un dixième de seconde, en guettant l'appui sur le bouton gauche. Juste après un clic, un
        // panneau peut s'ouvrir : on regarde bien plus souvent, pour partir avec lui.
        let turns = if eager.is_some_and(|t| Instant::now() < t) { 1 } else { 20 };
        for _ in 0..turns {
            std::thread::sleep(Duration::from_millis(5));
            if !is_mouse_down() {
                continue;
            }
            if let Some(start) = current {
                let mut drag = Drag::new(pointer().0, start);
                let mut last = start;
                let mut checked = Instant::now();
                let mut is_folded = false;
                while is_mouse_down() {
                    let Some(window) = window_frame(hwnd) else { break };
                    let (cursor, is_resize) = pointer();
                    if checked.elapsed() > Duration::from_millis(60) {
                        checked = Instant::now();
                        is_folded = reader.is_folded(window, scale);
                    }
                    if let Some(l) = drag.layout(cursor, is_resize, window, is_folded) {
                        if l != last {
                            last = l;
                            f(Some(l), true);
                        }
                    }
                    next_frame();
                }
                if last != start {
                    reader.share = (last.share > 0.0).then_some(last.share);
                    // Ce que Claude annonce là date du glisser : seule la suite sera neuve.
                    news = reader.read(hwnd, last.window, scale).map(|m| (m, Instant::now()));
                    current = Some(last);
                    hold = Some(Instant::now() + Duration::from_millis(STALE_MS));
                    f(current, false);
                } else {
                    // Simple clic : ce que Claude annoncera est neuf.
                    hold = None;
                }
            }
            eager = Some(Instant::now() + Duration::from_millis(600));
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une fenêtre réelle, mesurée : barre latérale à 420, panneau à sa largeur minimale.
    fn base() -> Layout {
        Layout {
            claude: 1,
            window: Frame { x: 0, y: 0, w: 1771, h: 1353 },
            scale: 1.0,
            sidebar: 300,
            sidebar_range: Some((216, 420)),
            panel: 400,
            share: 400.0 / 1469.0,
            panel_min: 280,
            chat_min: 320,
            top: 45,
        }
    }
    fn at(x: i32) -> Point {
        Point { x, y: 500 }
    }

    #[test]
    fn barre_laterale_bornee() {
        let l = base();
        let mut d = Drag::new(at(303), l);
        let mut left = |x: i32| d.layout(at(x), true, l.window, false).map(|l| l.sidebar);
        assert_eq!(left(303), None); // simple clic
        assert_eq!(left(350), Some(347));
        assert_eq!(left(900), Some(420)); // butée : jamais plus loin
        assert_eq!(left(440), Some(420)); // la souris revient, encore au-delà du bord
        assert_eq!(left(420), Some(417)); // elle repasse le bord : il repart
        assert_eq!(left(10), Some(216));
    }

    #[test]
    fn panneau_borne_des_deux_cotes() {
        let l = base();
        assert_eq!(l.chat_right(), 1370);
        let mut d = Drag::new(at(1370), l);
        let mut panel = |x: i32| d.layout(at(x), true, l.window, false).unwrap().panel;
        assert_eq!(panel(1300), 470);
        assert_eq!(panel(1760), 280);
        assert_eq!(panel(100), 1469 - 320);
    }

    #[test]
    fn panneau_garde_sa_proportion() {
        // Mesuré : 342 px de large barre repliée, ramené à 280 quand elle s'ouvre à 420.
        let folded = Layout { sidebar: 0, panel: 342, share: 342.0 / 1769.0, ..base() };
        let open = folded.with_sidebar(420);
        assert_eq!(open.panel, 280);
        assert_eq!(open.with_sidebar(0).panel, 342);
    }

    #[test]
    fn fenetre_deplacee_puis_agrandie() {
        let l = base();
        let mut d = Drag::new(at(900), l);
        let moved = d.layout(at(950), false, Frame { x: 50, y: -20, ..l.window }, false).unwrap();
        assert_eq!((moved.chat_left(), moved.chat_right()), (l.chat_left() + 50, l.chat_right() + 50));
        let wide = l.in_window(Frame { w: 2771, ..l.window });
        assert!((wide.panel - 672).abs() <= 1);
    }

    /// Mesuré : un panneau sans poignée fait 320 px, fenêtre normale ou agrandie.
    #[test]
    fn panneau_sans_poignee() {
        let l = Layout { panel: 320, share: 0.0, ..base() };
        assert_eq!(l.in_window(Frame { w: 3440, ..l.window }).panel, 320);
        assert_eq!(Drag::new(at(l.chat_right()), l).layout(at(1000), true, l.window, false), None);
    }

    /// Les pour cent annoncés par Claude, mesurés dans deux largeurs.
    #[test]
    fn largeurs_rondes() {
        for (room, percent, want) in [(1349.0, 21.0, 280.0), (1349.0, 24.0, 320.0), (1769.0, 16.0, 280.0), (1769.0, 18.0, 320.0)] {
            assert_eq!(round_width(room * percent / 100.0, room / 200.0), want);
        }
    }

    #[test]
    fn autres_glissers_ignores() {
        let l = base();
        assert_eq!(Drag::new(at(900), l).layout(at(1000), true, l.window, false), None);
        assert_eq!(Drag::new(at(301), l).layout(at(340), false, l.window, false), None); // défilement
        let above = Point { x: 301, y: -50 };
        assert_eq!(Drag::new(above, l).layout(at(340), true, l.window, false), None);
    }

    #[test]
    fn repliee_pendant_le_glisser() {
        let l = base();
        assert_eq!(Drag::new(at(301), l).layout(at(20), true, l.window, true).unwrap().sidebar, 0);
    }
}
