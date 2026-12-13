//! The layout of the main area, as in Zed: a tree of panes. A pane has its
//! own tabs. A split puts its children side by side (a row) or one above
//! the other (a column), each with a share of the split's length.
//!
//! The tree knows nothing of GPUI or receivers, so its tests run without a
//! window. `tab.rs` draws it, and `workspace.rs` holds it.

pub type PaneId = usize;

/// A pane gets no less than this share of its split when a divider moves.
const MIN_SHARE: f32 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Side by side.
    Row,
    /// One above the other.
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

impl Side {
    fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Row,
            Self::Up | Self::Down => Axis::Column,
        }
    }

    /// The new pane goes after the old one.
    fn after(self) -> bool {
        matches!(self, Self::Right | Self::Down)
    }
}

/// Where a moved tab goes in its new pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// After the last tab.
    End,
    /// Before the tab at this index.
    Before(usize),
    /// Into a new pane at this side of the pane.
    Split(Side),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pane<T> {
    pub id: PaneId,
    pub tabs: Vec<T>,
    pub active: usize,
    /// The sidebar reuses this tab even when a different tab is selected.
    pub preview: Option<usize>,
}

impl<T> Pane<T> {
    pub fn active_tab(&self) -> Option<&T> {
        self.tabs.get(self.active)
    }

    fn insert(&mut self, ix: usize, tab: T) {
        if let Some(preview) = &mut self.preview
            && ix <= *preview
        {
            *preview += 1;
        }
        self.tabs.insert(ix, tab);
        self.active = ix;
    }

    /// Removes a tab and keeps the selection on the same tab, or on its
    /// neighbor when the selected tab goes.
    fn remove(&mut self, ix: usize) -> T {
        let tab = self.tabs.remove(ix);
        self.preview = match self.preview {
            Some(i) if i == ix => None,
            Some(i) if i > ix => Some(i - 1),
            other => other,
        };
        if ix < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        tab
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Split<T> {
    pub id: usize,
    pub axis: Axis,
    pub children: Vec<Node<T>>,
    /// The share of each child; they add up to 1.
    pub sizes: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node<T> {
    Pane(Pane<T>),
    Split(Split<T>),
}

/// The tree as it is saved: without ids, and with tabs in any form.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved<T> {
    Pane {
        tabs: Vec<T>,
        active: usize,
    },
    Split {
        axis: Axis,
        sizes: Vec<f32>,
        children: Vec<Saved<T>>,
    },
}

/// A part of the main area, as fractions of its width and height.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

pub struct Panes<T> {
    root: Node<T>,
    focus: PaneId,
    /// A pane that fills the whole main area for a while.
    zoomed: Option<PaneId>,
    next_id: usize,
}

impl<T: Clone + PartialEq> Default for Panes<T> {
    fn default() -> Self {
        Self {
            root: Node::Pane(Pane {
                id: 0,
                tabs: Vec::new(),
                active: 0,
                preview: None,
            }),
            focus: 0,
            zoomed: None,
            next_id: 1,
        }
    }
}

impl<T: Clone + PartialEq> Panes<T> {
    pub fn root(&self) -> &Node<T> {
        &self.root
    }

    pub fn zoomed(&self) -> Option<&Pane<T>> {
        self.pane(self.zoomed?)
    }

    /// All panes, from the top left to the bottom right.
    pub fn panes(&self) -> Vec<&Pane<T>> {
        fn walk<'a, T>(node: &'a Node<T>, out: &mut Vec<&'a Pane<T>>) {
            match node {
                Node::Pane(pane) => out.push(pane),
                Node::Split(split) => split.children.iter().for_each(|c| walk(c, out)),
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    fn panes_mut(&mut self) -> Vec<&mut Pane<T>> {
        fn walk<'a, T>(node: &'a mut Node<T>, out: &mut Vec<&'a mut Pane<T>>) {
            match node {
                Node::Pane(pane) => out.push(pane),
                Node::Split(split) => split.children.iter_mut().for_each(|c| walk(c, out)),
            }
        }
        let mut out = Vec::new();
        walk(&mut self.root, &mut out);
        out
    }

    pub fn pane(&self, id: PaneId) -> Option<&Pane<T>> {
        self.panes().into_iter().find(|pane| pane.id == id)
    }

    fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane<T>> {
        self.panes_mut().into_iter().find(|pane| pane.id == id)
    }

    pub fn focused(&self) -> &Pane<T> {
        self.pane(self.focus).unwrap_or_else(|| self.panes()[0])
    }

    /// The selected tab of the focused pane.
    pub fn active_tab(&self) -> Option<&T> {
        self.focused().active_tab()
    }

    /// The pane and the index of a tab.
    pub fn find(&self, tab: &T) -> Option<(PaneId, usize)> {
        self.panes().into_iter().find_map(|pane| {
            let ix = pane.tabs.iter().position(|t| t == tab)?;
            Some((pane.id, ix))
        })
    }

    pub fn set_focus(&mut self, id: PaneId) {
        if self.pane(id).is_some() {
            self.focus = id;
            // A zoomed pane gives way when another pane takes the focus.
            if self.zoomed.is_some_and(|zoomed| zoomed != id) {
                self.zoomed = None;
            }
        }
    }

    /// Selects a tab and focuses its pane.
    pub fn select(&mut self, id: PaneId, ix: usize) {
        if let Some(pane) = self.pane_mut(id)
            && ix < pane.tabs.len()
        {
            pane.active = ix;
            self.set_focus(id);
        }
    }

    /// Shows a tab: where it already is, or in a new tab of the focused
    /// pane.
    pub fn open(&mut self, tab: T) {
        if let Some((id, ix)) = self.find(&tab) {
            self.select(id, ix);
            return self.keep_active();
        }
        let focus = self.focused().id;
        if let Some(pane) = self.pane_mut(focus) {
            pane.insert(pane.tabs.len(), tab);
        }
    }

    /// Selects an existing tab anywhere before reusing the focused pane's
    /// preview. Returns the replaced tab so the workspace can drop its view.
    pub fn preview(&mut self, tab: T) -> Option<T> {
        if let Some((id, ix)) = self.find(&tab) {
            self.select(id, ix);
            return None;
        }
        let pane = self.pane_mut(self.focus)?;
        if let Some(ix) = pane.preview {
            pane.active = ix;
            return Some(std::mem::replace(&mut pane.tabs[ix], tab));
        }
        pane.insert(pane.tabs.len(), tab);
        pane.preview = Some(pane.active);
        None
    }

    pub fn keep_active(&mut self) {
        if let Some(pane) = self.pane_mut(self.focus)
            && pane.preview == Some(pane.active)
        {
            pane.preview = None;
        }
    }

    /// Closes a tab. A pane without tabs closes too, unless it is the last
    /// one.
    pub fn close_tab(&mut self, id: PaneId, ix: usize) -> Option<T> {
        let pane = self.pane_mut(id)?;
        if ix >= pane.tabs.len() {
            return None;
        }
        let tab = pane.remove(ix);
        if pane.tabs.is_empty() {
            self.close_pane(id);
        }
        Some(tab)
    }

    /// Closes a pane with its tabs, unless it is the last one. Returns the
    /// tabs that closed.
    pub fn close_pane(&mut self, id: PaneId) -> Vec<T> {
        if self.panes().len() < 2 {
            return Vec::new();
        }
        let tabs = self.pane(id).map(|p| p.tabs.clone()).unwrap_or_default();
        let neighbor = self.neighbor_in_tree(id);
        remove_pane(&mut self.root, id);
        normalize(&mut self.root);
        if self.zoomed == Some(id) {
            self.zoomed = None;
        }
        if self.focus == id {
            self.focus = neighbor.unwrap_or_else(|| self.panes()[0].id);
        }
        tabs
    }

    /// The pane that takes the space of `id` when it closes.
    fn neighbor_in_tree(&self, id: PaneId) -> Option<PaneId> {
        let panes = self.panes();
        let ix = panes.iter().position(|p| p.id == id)?;
        let other = if ix > 0 { ix - 1 } else { ix + 1 };
        panes.get(other).map(|p| p.id)
    }

    /// Opens `tab` in a new pane at `side` of pane `id`, and focuses it.
    pub fn split(&mut self, id: PaneId, side: Side, tab: T) -> PaneId {
        let new_id = self.next_id;
        self.next_id += 1;
        let pane = Pane {
            id: new_id,
            tabs: vec![tab],
            active: 0,
            preview: None,
        };
        let split_id = self.next_id;
        self.next_id += 1;
        insert_beside(&mut self.root, id, side, Node::Pane(pane), split_id);
        normalize(&mut self.root);
        self.zoomed = None;
        self.focus = new_id;
        new_id
    }

    /// Moves a tab to another place, and focuses the pane it lands in.
    pub fn move_tab(&mut self, from: (PaneId, usize), to: PaneId, place: Place) {
        let Some(source) = self.pane(from.0) else {
            return;
        };
        if from.1 >= source.tabs.len() || self.pane(to).is_none() {
            return;
        }
        let alone = source.tabs.len() == 1;
        if from.0 == to {
            match place {
                // A pane cannot split off its only tab.
                Place::Split(_) if alone => return self.select(to, from.1),
                Place::End | Place::Before(_) => {
                    let pane = self.pane_mut(to).expect("checked above");
                    let tab = pane.remove(from.1);
                    let at = match place {
                        Place::Before(ix) if ix > from.1 => ix - 1,
                        Place::Before(ix) => ix,
                        _ => pane.tabs.len(),
                    };
                    let at = at.min(pane.tabs.len());
                    pane.insert(at, tab);
                    return self.set_focus(to);
                }
                Place::Split(_) => {}
            }
        }
        let tab = self.pane_mut(from.0).expect("checked above").remove(from.1);
        match place {
            Place::Split(side) => {
                self.split(to, side, tab);
            }
            Place::End | Place::Before(_) => {
                let pane = self.pane_mut(to).expect("checked above");
                let at = match place {
                    Place::Before(ix) => ix.min(pane.tabs.len()),
                    _ => pane.tabs.len(),
                };
                pane.insert(at, tab);
                self.set_focus(to);
            }
        }
        if self.pane(from.0).is_some_and(|p| p.tabs.is_empty()) {
            self.close_pane(from.0);
        }
    }

    /// Puts a tab at a place: moves it there when it is open, else opens it
    /// there. A sidebar row that is dropped on a pane comes here.
    pub fn place(&mut self, tab: T, to: PaneId, place: Place) {
        if let Some(from) = self.find(&tab) {
            return self.move_tab(from, to, place);
        }
        if self.pane(to).is_none() {
            return;
        }
        match place {
            Place::Split(side) => {
                self.split(to, side, tab);
            }
            Place::End | Place::Before(_) => {
                let pane = self.pane_mut(to).expect("checked above");
                let at = match place {
                    Place::Before(ix) => ix.min(pane.tabs.len()),
                    _ => pane.tabs.len(),
                };
                pane.insert(at, tab);
                self.set_focus(to);
            }
        }
    }

    /// Keeps only the tabs for which `keep` is true. Panes that lose all
    /// their tabs close, except the last one.
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        let mut emptied = Vec::new();
        for pane in self.panes_mut() {
            let selected = pane.active_tab().cloned();
            let preview = pane.preview.map(|ix| pane.tabs[ix].clone());
            let before = pane.tabs.len();
            pane.tabs.retain(&keep);
            pane.preview = preview.and_then(|p| pane.tabs.iter().position(|t| *t == p));
            pane.active = selected
                .and_then(|s| pane.tabs.iter().position(|t| *t == s))
                .unwrap_or(pane.tabs.len().saturating_sub(1));
            if pane.tabs.is_empty() && before > 0 {
                emptied.push(pane.id);
            }
        }
        for id in emptied {
            self.close_pane(id);
        }
    }

    /// One pane for each of `wanted`, which are one tab of each receiver.
    /// Every open tab goes into the pane of the first `wanted` that it
    /// belongs to, so nothing closes. Each pane selects its `wanted` tab.
    ///
    /// Four panes make a 2×2 grid. Wide views, such as charts, stack in
    /// rows; other views stand side by side.
    pub fn compare(&mut self, wanted: &[T], belongs: impl Fn(&T, &T) -> bool, wide: bool) {
        if wanted.is_empty() {
            return;
        }
        let old = self.panes();
        let previews: Vec<T> = old
            .iter()
            .filter_map(|p| p.preview.map(|ix| p.tabs[ix].clone()))
            .collect();
        let tabs = old.into_iter().flat_map(|p| p.tabs.clone());
        let focused = self.active_tab().cloned();
        let mut groups: Vec<Vec<T>> = vec![Vec::new(); wanted.len()];
        let mut homeless = Vec::new();
        for tab in tabs {
            match wanted.iter().position(|w| belongs(&tab, w)) {
                Some(ix) => groups[ix].push(tab),
                None => homeless.push(tab),
            }
        }
        let focus_ix = focused
            .and_then(|f| wanted.iter().position(|w| belongs(&f, w)))
            .unwrap_or(0);
        groups[focus_ix].extend(homeless);
        let mut panes: Vec<Node<T>> = Vec::new();
        let mut focus = 0;
        for (ix, (mut tabs, want)) in groups.into_iter().zip(wanted).enumerate() {
            let active = match tabs.iter().position(|t| t == want) {
                Some(active) => active,
                None => {
                    tabs.push(want.clone());
                    tabs.len() - 1
                }
            };
            let id = self.next_id;
            self.next_id += 1;
            if ix == focus_ix {
                focus = id;
            }
            // Keep the compared view, but leave unrelated previews reusable.
            let preview = tabs.iter().position(|t| t != want && previews.contains(t));
            panes.push(Node::Pane(Pane {
                id,
                tabs,
                active,
                preview,
            }));
        }
        self.root = if panes.len() == 4 && !wide {
            let bottom = panes.split_off(2);
            let row_bottom = self.new_split(Axis::Row, bottom);
            let row_top = self.new_split(Axis::Row, panes);
            self.new_split(Axis::Column, vec![row_top, row_bottom])
        } else if wide {
            self.new_split(Axis::Column, panes)
        } else {
            self.new_split(Axis::Row, panes)
        };
        normalize(&mut self.root);
        self.focus = focus;
        self.zoomed = None;
    }

    fn new_split(&mut self, axis: Axis, children: Vec<Node<T>>) -> Node<T> {
        let id = self.next_id;
        self.next_id += 1;
        let n = children.len();
        Node::Split(Split {
            id,
            axis,
            children,
            sizes: vec![1.0 / n as f32; n],
        })
    }

    /// Puts all tabs into one pane, in their order on screen, and keeps the
    /// focused tab selected.
    pub fn join(&mut self) {
        let focused = self.active_tab().cloned();
        let tabs: Vec<T> = self
            .panes()
            .into_iter()
            .flat_map(|p| p.tabs.clone())
            .collect();
        let active = focused
            .and_then(|f| tabs.iter().position(|t| *t == f))
            .unwrap_or(0);
        let pane = self.focused();
        let id = pane.id;
        let preview = pane
            .preview
            .and_then(|ix| tabs.iter().position(|t| *t == pane.tabs[ix]));
        self.root = Node::Pane(Pane {
            id,
            tabs,
            active,
            preview,
        });
        self.focus = id;
        self.zoomed = None;
    }

    /// Lets the focused pane fill the main area, or ends that.
    pub fn toggle_zoom(&mut self) {
        self.zoomed = match self.zoomed {
            Some(_) => None,
            None if self.panes().len() > 1 => Some(self.focus),
            None => None,
        };
    }

    /// The tree without ids, with each tab as `save` makes it, and the place
    /// of the focused pane in [`Self::panes`].
    pub fn save<U>(&self, save: impl Fn(&T) -> U) -> (Saved<U>, usize) {
        fn walk<T: Clone, U>(node: &Node<T>, save: &impl Fn(&T) -> U) -> Saved<U> {
            match node {
                Node::Pane(pane) => {
                    // A temporary preview must not come back as a kept tab.
                    let mut pane = pane.clone();
                    if let Some(ix) = pane.preview {
                        pane.remove(ix);
                    }
                    Saved::Pane {
                        tabs: pane.tabs.iter().map(save).collect(),
                        active: pane.active,
                    }
                }
                Node::Split(split) => Saved::Split {
                    axis: split.axis,
                    sizes: split.sizes.clone(),
                    children: split.children.iter().map(|c| walk(c, save)).collect(),
                },
            }
        }
        let focus = self.focused().id;
        let ix = self.panes().iter().position(|p| p.id == focus);
        (walk(&self.root, &save), ix.unwrap_or(0))
    }

    /// Builds the tree again. `open` gives the tab of a saved tab, or None
    /// when it cannot open now, such as when its receiver is not open. A
    /// pane that is left without tabs closes, and its neighbors take its
    /// space.
    pub fn restore<U>(saved: &Saved<U>, focus: usize, open: impl Fn(&U) -> Option<T>) -> Self {
        fn build<T, U>(
            saved: &Saved<U>,
            open: &impl Fn(&U) -> Option<T>,
            next_id: &mut usize,
        ) -> Node<T> {
            let id = *next_id;
            *next_id += 1;
            match saved {
                Saved::Pane { tabs, active } => {
                    // The saved selection, or its neighbor when it is gone.
                    let before = tabs[..(*active).min(tabs.len())]
                        .iter()
                        .filter(|tab| open(tab).is_some())
                        .count();
                    let tabs: Vec<T> = tabs.iter().filter_map(open).collect();
                    let active = before.min(tabs.len().saturating_sub(1));
                    Node::Pane(Pane {
                        id,
                        tabs,
                        active,
                        preview: None,
                    })
                }
                Saved::Split {
                    axis,
                    sizes,
                    children,
                } => {
                    let n = children.len();
                    let total: f32 = sizes.iter().sum();
                    let sizes = if sizes.len() == n && total > 0.0 {
                        sizes.iter().map(|size| size / total).collect()
                    } else {
                        vec![1.0 / n.max(1) as f32; n]
                    };
                    let children = children.iter().map(|c| build(c, open, next_id)).collect();
                    Node::Split(Split {
                        id,
                        axis: *axis,
                        children,
                        sizes,
                    })
                }
            }
        }
        let mut next_id = 0;
        let mut root = build(saved, &open, &mut next_id);
        normalize(&mut root);
        // A split without children, from a file that was edited by hand.
        if matches!(&root, Node::Split(split) if split.children.is_empty()) {
            return Self::default();
        }
        let mut this = Self {
            root,
            focus: 0,
            zoomed: None,
            next_id,
        };
        let panes = this.panes();
        let focus = panes.get(focus).unwrap_or(&panes[0]).id;
        let empty: Vec<PaneId> = panes
            .iter()
            .filter(|pane| pane.tabs.is_empty())
            .map(|pane| pane.id)
            .collect();
        this.focus = focus;
        for id in empty {
            this.close_pane(id);
        }
        this
    }

    /// Moves the divider before child `ix` of a split to `at`, a fraction
    /// of the split's length.
    pub fn resize(&mut self, split_id: usize, ix: usize, at: f32) {
        fn find<T>(node: &mut Node<T>, id: usize) -> Option<&mut Split<T>> {
            let Node::Split(split) = node else {
                return None;
            };
            if split.id == id {
                return Some(split);
            }
            split.children.iter_mut().find_map(|c| find(c, id))
        }
        let Some(split) = find(&mut self.root, split_id) else {
            return;
        };
        if ix == 0 || ix >= split.sizes.len() {
            return;
        }
        let start: f32 = split.sizes[..ix - 1].iter().sum();
        let pair = split.sizes[ix - 1] + split.sizes[ix];
        if pair < 2.0 * MIN_SHARE {
            return;
        }
        let first = (at - start).clamp(MIN_SHARE, pair - MIN_SHARE);
        split.sizes[ix - 1] = first;
        split.sizes[ix] = pair - first;
    }

    /// The pane id at each place on screen, as fractions of the main area.
    fn rects(&self) -> Vec<(PaneId, Rect)> {
        fn walk<T>(node: &Node<T>, rect: Rect, out: &mut Vec<(PaneId, Rect)>) {
            match node {
                Node::Pane(pane) => out.push((pane.id, rect)),
                Node::Split(split) => {
                    let mut offset = 0.0;
                    for (child, size) in split.children.iter().zip(&split.sizes) {
                        let part = match split.axis {
                            Axis::Row => Rect {
                                x: rect.x + offset * rect.w,
                                w: size * rect.w,
                                ..rect
                            },
                            Axis::Column => Rect {
                                y: rect.y + offset * rect.h,
                                h: size * rect.h,
                                ..rect
                            },
                        };
                        offset += size;
                        walk(child, part, out);
                    }
                }
            }
        }
        let mut out = Vec::new();
        let whole = Rect {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        };
        walk(&self.root, whole, &mut out);
        out
    }

    /// The pane next to the focused pane at `side`: of the panes that touch
    /// that side, the one nearest to its middle.
    pub fn neighbor(&self, side: Side) -> Option<PaneId> {
        const EPS: f32 = 1e-4;
        let rects = self.rects();
        let (_, f) = *rects.iter().find(|(id, _)| *id == self.focused().id)?;
        let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0);
        rects
            .iter()
            .filter(|(id, _)| *id != self.focused().id)
            .filter_map(|(id, r)| {
                let (touches, shared, distance) = match side {
                    Side::Left => (
                        (r.x + r.w - f.x).abs() < EPS,
                        overlap(r.y, r.y + r.h, f.y, f.y + f.h),
                        ((r.y + r.h / 2.0) - (f.y + f.h / 2.0)).abs(),
                    ),
                    Side::Right => (
                        (r.x - (f.x + f.w)).abs() < EPS,
                        overlap(r.y, r.y + r.h, f.y, f.y + f.h),
                        ((r.y + r.h / 2.0) - (f.y + f.h / 2.0)).abs(),
                    ),
                    Side::Up => (
                        (r.y + r.h - f.y).abs() < EPS,
                        overlap(r.x, r.x + r.w, f.x, f.x + f.w),
                        ((r.x + r.w / 2.0) - (f.x + f.w / 2.0)).abs(),
                    ),
                    Side::Down => (
                        (r.y - (f.y + f.h)).abs() < EPS,
                        overlap(r.x, r.x + r.w, f.x, f.x + f.w),
                        ((r.x + r.w / 2.0) - (f.x + f.w / 2.0)).abs(),
                    ),
                };
                (touches && shared > EPS).then_some((*id, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }
}

/// Where a tab dropped at (`x`, `y`) lands, as fractions of a pane's body:
/// near an edge (the outer quarter) it splits the pane there, else it goes
/// into the pane (None).
pub fn drop_zone(x: f32, y: f32) -> Option<Side> {
    let edges = [
        (Side::Left, x),
        (Side::Right, 1.0 - x),
        (Side::Up, y),
        (Side::Down, 1.0 - y),
    ];
    let (side, distance) = edges
        .into_iter()
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .expect("four edges");
    (distance < 0.25).then_some(side)
}

/// Puts `new` next to the pane `target`: into its split when the split has
/// the same axis, else in a new split with the pane.
fn insert_beside<T>(node: &mut Node<T>, target: PaneId, side: Side, new: Node<T>, split_id: usize) {
    let mut new = Some(new);
    insert(node, target, side, &mut new, split_id);

    fn insert<T>(
        node: &mut Node<T>,
        target: PaneId,
        side: Side,
        new: &mut Option<Node<T>>,
        split_id: usize,
    ) {
        match node {
            Node::Pane(pane) if pane.id == target => {
                let Some(new) = new.take() else { return };
                let old = std::mem::replace(node, placeholder());
                let children = if side.after() {
                    vec![old, new]
                } else {
                    vec![new, old]
                };
                *node = Node::Split(Split {
                    id: split_id,
                    axis: side.axis(),
                    children,
                    sizes: vec![0.5, 0.5],
                });
            }
            Node::Pane(_) => {}
            Node::Split(split) => {
                let hit = split
                    .children
                    .iter()
                    .position(|c| matches!(c, Node::Pane(p) if p.id == target));
                match hit {
                    Some(ix) if split.axis == side.axis() => {
                        let Some(new) = new.take() else { return };
                        let half = split.sizes[ix] / 2.0;
                        split.sizes[ix] = half;
                        let at = if side.after() { ix + 1 } else { ix };
                        split.children.insert(at, new);
                        split.sizes.insert(at, half);
                    }
                    _ => {
                        for child in &mut split.children {
                            if new.is_none() {
                                return;
                            }
                            insert(child, target, side, new, split_id);
                        }
                    }
                }
            }
        }
    }
}

/// Takes the pane out of its split and gives its share to its neighbors.
fn remove_pane<T>(node: &mut Node<T>, target: PaneId) {
    let Node::Split(split) = node else { return };
    if let Some(ix) = split
        .children
        .iter()
        .position(|c| matches!(c, Node::Pane(p) if p.id == target))
    {
        split.children.remove(ix);
        let share = split.sizes.remove(ix);
        let rest: f32 = split.sizes.iter().sum();
        for size in &mut split.sizes {
            *size += share * *size / rest.max(f32::EPSILON);
        }
        return;
    }
    for child in &mut split.children {
        remove_pane(child, target);
    }
}

/// Replaces a split of one child with the child, and merges a split into its
/// parent when both have the same axis.
fn normalize<T>(node: &mut Node<T>) {
    let Node::Split(split) = node else { return };
    split.children.iter_mut().for_each(normalize);
    if split.children.len() == 1 {
        let child = split.children.pop().expect("one child");
        *node = child;
        return;
    }
    let axis = split.axis;
    let mut children = Vec::new();
    let mut sizes = Vec::new();
    for (child, size) in split.children.drain(..).zip(split.sizes.drain(..)) {
        match child {
            Node::Split(inner) if inner.axis == axis => {
                children.extend(inner.children);
                sizes.extend(inner.sizes.iter().map(|s| s * size));
            }
            child => {
                children.push(child);
                sizes.push(size);
            }
        }
    }
    split.children = children;
    split.sizes = sizes;
}

fn placeholder<T>() -> Node<T> {
    Node::Split(Split {
        id: usize::MAX,
        axis: Axis::Row,
        children: Vec::new(),
        sizes: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::{Axis, Node, Panes, Place, Saved, Side, drop_zone};

    /// A tab: a receiver number and a view.
    type Tab = (u8, &'static str);

    fn with(tabs: &[Tab]) -> Panes<Tab> {
        let mut panes = Panes::default();
        for tab in tabs {
            panes.open(*tab);
        }
        panes
    }

    fn tabs_of(panes: &Panes<Tab>) -> Vec<Vec<Tab>> {
        panes.panes().iter().map(|p| p.tabs.clone()).collect()
    }

    fn shape(node: &Node<Tab>) -> String {
        match node {
            Node::Pane(pane) => format!("{}", pane.tabs.len()),
            Node::Split(split) => {
                let kids: Vec<String> = split.children.iter().map(shape).collect();
                let axis = if split.axis == Axis::Row {
                    "row"
                } else {
                    "col"
                };
                format!("{axis}[{}]", kids.join(","))
            }
        }
    }

    #[test]
    fn a_split_in_the_same_direction_joins_the_row_and_halves_the_share() {
        let mut panes = with(&[(1, "sky")]);
        let first = panes.focused().id;
        let second = panes.split(first, Side::Right, (2, "sky"));
        // Split the first pane again to the right: the row gets three panes,
        // with the new one between the first two.
        panes.split(first, Side::Right, (3, "sky"));
        assert_eq!(shape(panes.root()), "row[1,1,1]");
        assert_eq!(
            tabs_of(&panes),
            vec![vec![(1, "sky")], vec![(3, "sky")], vec![(2, "sky")]]
        );
        let Node::Split(split) = panes.root() else {
            panic!()
        };
        assert_eq!(split.sizes, vec![0.25, 0.25, 0.5]);
        // Split the second pane down: it becomes a column in the row.
        panes.split(second, Side::Down, (4, "sky"));
        assert_eq!(shape(panes.root()), "row[1,1,col[1,1]]");
    }

    #[test]
    fn closing_the_last_tab_closes_the_pane_and_its_split_but_not_the_last_pane() {
        let mut panes = with(&[(1, "sky")]);
        let first = panes.focused().id;
        let second = panes.split(first, Side::Left, (2, "sky"));
        assert_eq!(tabs_of(&panes), vec![vec![(2, "sky")], vec![(1, "sky")]]);
        panes.close_tab(second, 0);
        assert_eq!(shape(panes.root()), "1");
        assert_eq!(panes.focused().id, first);
        panes.close_tab(first, 0);
        assert_eq!(shape(panes.root()), "0");
        assert_eq!(panes.active_tab(), None);
    }

    #[test]
    fn a_removed_pane_gives_its_share_to_the_others_and_inner_splits_merge() {
        let mut panes = with(&[(1, "sky")]);
        let a = panes.focused().id;
        let b = panes.split(a, Side::Right, (2, "sky"));
        let c = panes.split(b, Side::Down, (3, "sky"));
        panes.split(c, Side::Right, (4, "sky"));
        assert_eq!(shape(panes.root()), "row[1,col[1,row[1,1]]]");
        // Without pane b the column has one child, so the inner row joins
        // the outer row.
        panes.close_pane(b);
        assert_eq!(shape(panes.root()), "row[1,1,1]");
        let Node::Split(split) = panes.root() else {
            panic!()
        };
        assert_eq!(split.sizes, vec![0.5, 0.25, 0.25]);
    }

    #[test]
    fn dragging_a_tab_to_an_edge_splits_and_the_empty_source_closes() {
        let mut panes = with(&[(1, "sky"), (1, "pvt")]);
        let a = panes.focused().id;
        // The only tab of a pane cannot split off its own pane.
        let b = panes.split(a, Side::Right, (2, "sky"));
        panes.move_tab((b, 0), b, Place::Split(Side::Down));
        assert_eq!(shape(panes.root()), "row[2,1]");
        // Drag rx2's sky below pane a: pane b empties and closes.
        panes.move_tab((b, 0), a, Place::Split(Side::Down));
        assert_eq!(shape(panes.root()), "col[2,1]");
        assert_eq!(panes.active_tab(), Some(&(2, "sky")));
        // Drag pvt from a onto the tab bar of the new pane, before its tab.
        let bottom = panes.focused().id;
        panes.move_tab((a, 1), bottom, Place::Before(0));
        assert_eq!(
            tabs_of(&panes),
            vec![vec![(1, "sky")], vec![(1, "pvt"), (2, "sky")]]
        );
        assert_eq!(panes.active_tab(), Some(&(1, "pvt")));
    }

    #[test]
    fn reordering_in_one_pane_counts_the_index_before_the_tab_leaves() {
        let mut panes = with(&[(1, "a"), (1, "b"), (1, "c")]);
        let id = panes.focused().id;
        panes.move_tab((id, 0), id, Place::Before(2));
        assert_eq!(tabs_of(&panes), vec![vec![(1, "b"), (1, "a"), (1, "c")]]);
        panes.move_tab((id, 2), id, Place::Before(0));
        assert_eq!(tabs_of(&panes), vec![vec![(1, "c"), (1, "b"), (1, "a")]]);
        assert_eq!(panes.active_tab(), Some(&(1, "c")));
    }

    #[test]
    fn opening_a_tab_that_shows_in_another_pane_focuses_that_pane() {
        let mut panes = with(&[(1, "sky")]);
        let a = panes.focused().id;
        let b = panes.split(a, Side::Right, (2, "sky"));
        panes.open((1, "sky"));
        assert_eq!(panes.focused().id, a);
        panes.open((1, "pvt"));
        assert_eq!(tabs_of(&panes)[0], vec![(1, "sky"), (1, "pvt")]);
        assert_eq!(panes.pane(b).unwrap().tabs, vec![(2, "sky")]);
    }

    #[test]
    fn browsing_reuses_only_the_focused_preview_and_finds_tabs_across_panes() {
        let mut panes = with(&[(1, "sky")]);
        let left = panes.focused().id;
        let right = panes.split(left, Side::Right, (2, "sky"));
        assert_eq!(panes.preview((2, "signals")), None);
        panes.set_focus(left);
        panes.preview((1, "signals"));
        assert_eq!(panes.preview((2, "signals")), None);
        assert_eq!(panes.focused().id, right);
        panes.preview((2, "sky"));
        assert_eq!(panes.preview((2, "health")), Some((2, "signals")));
        assert_eq!(panes.active_tab(), Some(&(2, "health")));
        assert_eq!(
            tabs_of(&panes),
            vec![
                vec![(1, "sky"), (1, "signals")],
                vec![(2, "sky"), (2, "health")]
            ]
        );
    }

    #[test]
    fn keeping_a_preview_from_the_tab_or_sidebar_saves_it_once() {
        let mut panes = with(&[(1, "sky")]);
        panes.preview((1, "health"));
        panes.keep_active();
        panes.preview((1, "signals"));
        panes.open((1, "signals"));
        panes.preview((1, "raw"));
        let (saved, focus) = panes.save(|tab| *tab);
        let back = Panes::restore(&saved, focus, |tab| Some(*tab));
        assert_eq!(
            back.focused().tabs,
            [(1, "sky"), (1, "health"), (1, "signals")]
        );
        assert_eq!(back.active_tab(), Some(&(1, "signals")));
        assert_eq!(panes.active_tab(), Some(&(1, "raw")));
    }

    #[test]
    fn moving_a_preview_keeps_it_and_leaves_other_previews_in_place() {
        let mut panes = with(&[(1, "pvt")]);
        let left = panes.focused().id;
        panes.preview((1, "sky"));
        let right = panes.split(left, Side::Right, (2, "pvt"));
        panes.preview((2, "sky"));
        panes.place((1, "sky"), right, Place::Before(0));
        panes.close_tab(right, 1);
        assert_eq!(panes.preview((2, "raw")), Some((2, "sky")));
        assert_eq!(panes.focused().tabs, [(1, "sky"), (2, "raw")]);
        assert_eq!(panes.pane(left).unwrap().preview, None);
        panes.retain(|t| t.0 != 2);
        assert_eq!(panes.preview((1, "health")), None);
    }

    #[test]
    fn compare_keeps_the_compared_tabs_and_reuses_other_previews() {
        let mut panes = with(&[(1, "pvt")]);
        panes.preview((1, "sky"));
        panes.split(panes.focused().id, Side::Right, (2, "pvt"));
        panes.preview((2, "raw"));
        panes.preview((1, "sky"));
        panes.compare(&[(1, "sky"), (2, "sky")], |a, b| a.0 == b.0, false);
        assert_eq!(panes.preview((1, "signals")), None);
        panes.preview((2, "sky"));
        assert_eq!(panes.preview((2, "health")), Some((2, "raw")));
        panes.join();
        assert_eq!(panes.preview((2, "signals")), Some((2, "health")));
        assert!(panes.find(&(1, "sky")).is_some());
        assert!(panes.find(&(2, "sky")).is_some());
    }

    #[test]
    fn closing_a_receiver_removes_its_tabs_and_its_empty_panes() {
        let mut panes = with(&[(1, "sky"), (2, "pvt")]);
        let a = panes.focused().id;
        panes.split(a, Side::Right, (2, "sky"));
        panes.retain(|tab| tab.0 != 2);
        assert_eq!(tabs_of(&panes), vec![vec![(1, "sky")]]);
        assert_eq!(panes.active_tab(), Some(&(1, "sky")));
    }

    #[test]
    fn compare_makes_a_grid_of_four_and_moves_each_receivers_tabs_to_its_pane() {
        let mut panes = with(&[(1, "pvt"), (3, "sig"), (1, "sky")]);
        let wanted = [(1, "sky"), (2, "sky"), (3, "sky"), (4, "sky")];
        panes.compare(&wanted, |a, b| a.0 == b.0, false);
        assert_eq!(shape(panes.root()), "col[row[2,1],row[2,1]]");
        assert_eq!(
            tabs_of(&panes),
            vec![
                vec![(1, "pvt"), (1, "sky")],
                vec![(2, "sky")],
                vec![(3, "sig"), (3, "sky")],
                vec![(4, "sky")],
            ]
        );
        let selected: Vec<_> = panes
            .panes()
            .iter()
            .map(|p| *p.active_tab().unwrap())
            .collect();
        assert_eq!(selected, wanted);
        // The focus stays with the receiver of the focused tab.
        assert_eq!(panes.active_tab(), Some(&(1, "sky")));

        panes.join();
        assert_eq!(shape(panes.root()), "6");
        assert_eq!(panes.active_tab(), Some(&(1, "sky")));
    }

    #[test]
    fn compare_stacks_wide_views_and_puts_three_side_by_side() {
        let mut panes = with(&[(2, "chart")]);
        let wanted = [(1, "chart"), (2, "chart"), (3, "chart"), (4, "chart")];
        panes.compare(&wanted, |a, b| a.0 == b.0, true);
        assert_eq!(shape(panes.root()), "col[1,1,1,1]");
        assert_eq!(panes.active_tab(), Some(&(2, "chart")));
        // rx4's tab has no pane of its own now, so it goes to the pane of
        // the focused receiver.
        panes.compare(&wanted[..3], |a, b| a.0 == b.0, false);
        assert_eq!(shape(panes.root()), "row[1,2,1]");
    }

    #[test]
    fn a_divider_moves_between_its_two_panes_and_keeps_a_minimum_share() {
        let mut panes = with(&[(1, "sky")]);
        let a = panes.focused().id;
        let b = panes.split(a, Side::Right, (2, "sky"));
        panes.split(b, Side::Right, (3, "sky"));
        let Node::Split(split) = panes.root() else {
            panic!()
        };
        let id = split.id;
        // Sizes are 0.5, 0.25, 0.25. The divider before the third pane
        // moves to 60% of the row: only the second and third panes change.
        panes.resize(id, 2, 0.6);
        let Node::Split(split) = panes.root() else {
            panic!()
        };
        assert!((split.sizes[0] - 0.5).abs() < 1e-6);
        assert!((split.sizes[1] - 0.1).abs() < 1e-6);
        assert!((split.sizes[2] - 0.4).abs() < 1e-6);
        panes.resize(id, 1, 0.0);
        let Node::Split(split) = panes.root() else {
            panic!()
        };
        assert!((split.sizes[0] - 0.08).abs() < 1e-6);
    }

    #[test]
    fn the_neighbor_is_the_pane_that_touches_the_side_nearest_its_middle() {
        let mut panes = with(&[(1, "sky")]);
        let wanted = [(1, "sky"), (2, "sky"), (3, "sky"), (4, "sky")];
        panes.compare(&wanted, |a, b| a.0 == b.0, false);
        let ids: Vec<_> = panes.panes().iter().map(|p| p.id).collect();
        // The grid is 1 2 / 3 4, and pane 1 has the focus.
        assert_eq!(panes.neighbor(Side::Right), Some(ids[1]));
        assert_eq!(panes.neighbor(Side::Down), Some(ids[2]));
        assert_eq!(panes.neighbor(Side::Left), None);
        panes.set_focus(ids[3]);
        assert_eq!(panes.neighbor(Side::Up), Some(ids[1]));
        assert_eq!(panes.neighbor(Side::Left), Some(ids[2]));
    }

    #[test]
    fn zoom_ends_when_another_pane_takes_the_focus() {
        let mut panes = with(&[(1, "sky")]);
        let a = panes.focused().id;
        let b = panes.split(a, Side::Right, (2, "sky"));
        panes.toggle_zoom();
        assert_eq!(panes.zoomed().map(|p| p.id), Some(b));
        panes.set_focus(a);
        assert_eq!(panes.zoomed(), None);
    }

    #[test]
    fn placing_a_tab_moves_it_when_open_and_opens_it_when_not() {
        let mut panes = with(&[(1, "sky")]);
        let a = panes.focused().id;
        let b = panes.split(a, Side::Right, (2, "sky"));
        // A new tab dropped at the end of pane a.
        panes.place((1, "pvt"), a, Place::End);
        assert_eq!(tabs_of(&panes)[0], vec![(1, "sky"), (1, "pvt")]);
        assert_eq!(panes.focused().id, a);
        // An open tab moves: rx2's sky leaves pane b, which closes.
        panes.place((2, "sky"), a, Place::Before(0));
        assert_eq!(
            tabs_of(&panes),
            vec![vec![(2, "sky"), (1, "sky"), (1, "pvt")]]
        );
        assert!(panes.pane(b).is_none());
        // A new tab dropped on an edge opens in a new pane.
        panes.place((3, "sky"), a, Place::Split(Side::Up));
        assert_eq!(shape(panes.root()), "col[1,3]");
    }

    #[test]
    fn a_drop_near_an_edge_splits_there_and_in_the_middle_moves_into_the_pane() {
        assert_eq!(drop_zone(0.1, 0.5), Some(Side::Left));
        assert_eq!(drop_zone(0.9, 0.3), Some(Side::Right));
        assert_eq!(drop_zone(0.4, 0.05), Some(Side::Up));
        assert_eq!(drop_zone(0.6, 0.8), Some(Side::Down));
        assert_eq!(drop_zone(0.5, 0.5), None);
        assert_eq!(drop_zone(0.26, 0.74), None);
    }

    #[test]
    fn a_restored_tree_keeps_its_shape_and_closes_the_panes_it_cannot_fill() {
        let mut panes = with(&[(1, "pvt"), (3, "sig"), (1, "sky")]);
        let wanted = [(1, "sky"), (2, "sky"), (3, "sky"), (4, "sky")];
        panes.compare(&wanted, |a, b| a.0 == b.0, false);
        let Node::Split(outer) = panes.root() else {
            panic!()
        };
        let top = outer.id;
        panes.resize(top, 1, 0.7);
        let rx3 = panes.panes()[2].id;
        panes.set_focus(rx3);
        let (saved, focus) = panes.save(|tab| *tab);
        assert_eq!(focus, 2);

        let all = Panes::restore(&saved, focus, |tab: &Tab| Some(*tab));
        assert_eq!(shape(all.root()), "col[row[2,1],row[2,1]]");
        assert_eq!(all.active_tab(), Some(&(3, "sky")));
        let Node::Split(outer) = all.root() else {
            panic!()
        };
        assert!((outer.sizes[0] - 0.7).abs() < 1e-6);

        // Only rx1 and rx3 open again, and rx3's sky plot is not wanted:
        // the panes of rx2 and rx4 close, and rx3's pane selects its other
        // tab.
        let some = Panes::restore(&saved, focus, |tab: &Tab| {
            (tab.0 == 1 || *tab == (3, "sig")).then_some(*tab)
        });
        assert_eq!(shape(some.root()), "col[2,1]");
        assert_eq!(some.active_tab(), Some(&(3, "sig")));

        let none = Panes::restore(&saved, focus, |_: &Tab| None::<Tab>);
        assert_eq!(shape(none.root()), "0");
        let bad = Saved::<Tab>::Split {
            axis: Axis::Row,
            sizes: Vec::new(),
            children: Vec::new(),
        };
        assert_eq!(
            shape(Panes::restore(&bad, 0, |t: &Tab| Some(*t)).root()),
            "0"
        );
    }
}
