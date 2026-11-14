//! The Fortnite 1.8 Battle Royale lobby screen (UMG) decoded from the cooked widget blueprints and rendered through the UI draw list.
//!
//! The generic interpreter (`umg`, `layout`, `paint`, `styles`, `slate_mat`) renders the packages as they are. The code in THIS file only reproduces what the
//! 1.8 client does natively around them; each piece names its source:
//! * composition: `FrontEnd::InitForSubGame` (Kismet) creates `AthenaTabsScreen_C` for `ESubGame::Athena` and pushes it into `MainContentStack`;
//! * tab buttons: `HorizontalTabList_C` (`FortTabListWidgetBase`) creates one `TabButtonType` per `PreregisteredTabInfoArray` entry that is not `bHidden`,
//!   `AthenaTabsScreen::HandleTabCreated` (Kismet) then calls `SetStyle(ButtonStyle-Tab-Main)`, `ButtonText = TextToUpper(ButtonText)` and `ShowText`;
//! * the first tab content is `AthenaLobby_C` (`TabContentType` of the first registration) in `TopTabContentWidgetSwitcher`;
//! * bottom bar buttons: `InputReflector::OnButtonAdded` (Kismet) for the actions `AthenaLobby::InitializeInput` / `RefreshInput` (Kismet) registered, text from
//!   `InputActionDataTable` (`DisplayName`), visibility from the row's keyboard state (`OverrrideStateForInputType[0]`) unless the handler state was set;
//! * rotator labels: `AthenaMatchmakingWidget::SetAutoFillOptions` (Kismet) and the native `FortAthenaMatchmakingWidget` playlist strings (locres ns
//!   `Fortnite.FortAthenaMatchmakingWidget`, keys also present as UTF-16 literals in the exe at RVA 0x4ab1d68 / 0x4ade360);
//! * player pads: `LobbyPlayerPadTop` / `LobbyPlayerAddPlayer` (the widgets the lobby pad actors host; placed by the caller at projected screen points).
pub mod layout;
pub mod paint;
pub mod slate_mat;
pub mod store;
pub mod styles;
pub mod umg;
#[cfg(test)]
mod tests;

use crate::draw::RenderList;
use crate::layout::Rect;
use crate::scene::UiContext;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use store::Store;
use styles::BtnState;
use umg::{Ui, Vis};

pub const FRONTEND: &str = "/Game/UI/Foundation/StateLayouts/FrontEnd.FrontEnd_C";
pub const TABS_SCREEN: &str = "/Game/Athena/UI/Frontend/AthenaTabsScreen.AthenaTabsScreen_C";
pub const LOBBY: &str = "/Game/Athena/UI/Frontend/AthenaLobby.AthenaLobby_C";
pub const ICON_TAB_BUTTON: &str = "/Game/UI/Foundation/Buttons/IconTabButton.IconTabButton_C";
pub const PAD_TOP: &str = "/Game/UI/Frontend/Lobby/PlayerPad/LobbyPlayerPadTop.LobbyPlayerPadTop_C";
pub const PAD_ADD: &str = "/Game/UI/Frontend/Lobby/PlayerPad/LobbyPlayerAddPlayer.LobbyPlayerAddPlayer_C";
const INPUT_ACTIONS: &str = "/Game/UI/Foundation/Input/InputActionDataTable";
/// The STORE tab's page (`TabContentType` of the `AthenaStore` registration) and the tile it adds per real-money offer (`StoreMain_Root::AddOffer`).
pub const STORE_MAIN: &str = "/Game/UI/Frontend/StoreMain/StoreMain_Root.StoreMain_Root_C";
const MTX_OFFER: &str = "/Game/UI/Frontend/StoreMain/StoreMain_MTXOffer.StoreMain_MTXOffer_C";
/// The STORE tab's V-Bucks packs (amount, price text), the offers Retrora's server lists (`server/src/og.rs` `VBUCKS_PACKS`, `pack_cents`): buying one is free.
pub const VBUCKS_PACKS: [(i64, &str); 5] = [(1000, "$9.99"), (2800, "$24.99"), (4200, "$34.99"), (7500, "$59.99"), (13500, "$99.99")];
/// `FortPublicAccountInfo.BattleRoyaleLevel`'s XP per level and the season's chase rewards (`AthenaLevelUpData` rows)
const SEASON_XP_TABLE: &str = "/Game/Balance/DataTables/Athena/SeasonXpTable";
/// `EFortRarity` in enum order: the index is the `RarityCollection` row of `/Game/Balance/RarityData` (same table as `fn_pose::cosmetics::RARITY_NAMES`)
const RARITY_NAMES: [&str; 10] = ["Handmade", "Ordinary", "Sturdy", "Quality", "Fine", "Elegant", "Masterwork", "Epic", "Badass", "Legendary"];

/// A world-space lobby pad widget (screen-space `UWidgetComponent`) placed by the caller at the projected component location (pixels).
#[derive(Clone, Debug)]
pub enum PadKind {
    /// `LobbyPlayerPadTop`: crown (party leader), name (None = the serialized design-time text), ready state
    Player { name: Option<String>, leader: bool, ready: bool },
    /// `LobbyPlayerAddPlayer`: the empty party slot "+" marker
    Empty,
}
#[derive(Clone, Debug)]
pub struct Pad {
    /// projected location of the pad's `UWidgetComponent` (pixels)
    pub x: f32, pub y: f32,
    /// `UWidgetComponent.Pivot` (read from the pad blueprint: name plate (0.5, 1.0), "+" marker default (0.5, 0.5)); the widget's desired-size box is placed at `anchor - size * pivot`
    pub pivot: [f32; 2],
    pub kind: PadKind }

/// Runtime-driven parts of the screen (everything else is the widget data). Defaults = the settled state of a freshly entered lobby.
#[derive(Clone, Debug)]
pub struct LobbyState {
    /// index into the visible tab registrations (0 = Lobby)
    pub selected_tab: usize,
    pub hovered_tab: Option<usize>,
    /// `AthenaRotator` of the playlist: 0 = Solo, 1 = Duo, 2 = Squad
    pub playlist: usize,
    /// `TeamFillRotator` selection the player chose for Squad (`bCurrentSquadFill`): 0 = first `SetAutoFillOptions` entry ("No Fill"), 1 = second ("Fill").
    /// Solo / Duo force their own index (see [`team_fill_rule`]).
    pub team_fill: usize,
    /// `PartyGameState::IsLocalPlayerPartyLeader` (a local party of one is its own leader): non-leaders get both rotators disabled
    pub party_leader: bool,
    /// `FortPrivateAccountInfo.MtxBalance` (V-Bucks) shown by `MTXButton.Amount` (`CommonNumericTextBlock::SetCurrentValue(float)` from `Construct` /
    /// `UpdateAmount`); runtime account data, default 0
    pub mtx_balance: i64,
    /// `PlayerPanel` ("PLAYER MENU"): hidden until a lobby player pad is hovered / clicked (`AthenaLobby` Kismet)
    pub player_panel: bool,
    pub play_hovered: bool,
    /// world-space pad widgets (name plates / empty party slots) at projected screen points
    pub pads: Vec<Pad>,
    /// the `CommonButton` under the pointer / pressed (widget ids of the composed tree, set by `athena_locker::controller`): hover and press button states
    pub hover_widget: Option<usize>,
    pub press_widget: Option<usize>,
    /// the Locker tab (`athena_locker`): owned items, equipped items, the open picker
    pub locker: crate::screens::athena_locker::LockerView,
    /// `FortPublicAccountInfo.BattleRoyaleLevel`: `Level` and `LevelXp` (XP earned inside the level), shown by `PlayerEmblemAndXp`; a fresh account is 0 / 0
    pub br_level: i64,
    pub br_level_xp: i64,
}
impl Default for LobbyState {
    fn default() -> Self { LobbyState { selected_tab: 0, hovered_tab: None, playlist: 0, team_fill: 0, party_leader: true, mtx_balance: 0, player_panel: false, play_hovered: false, pads: vec![], hover_widget: None, press_widget: None, locker: Default::default(), br_level: 0, br_level_xp: 0 } }
}

/// The native `FortAthenaMatchmakingWidget` refresh (exe RVA 0x2eb0a20, called from `OnPlaylistRotatorChanged` 0x2e96470 / the party-state updates) for
/// `CurrentPlaylist` (`+0x250`: 0 Solo, 1 Duo, 2 Squad) and `bCurrentSquadFill` (`+0x251`), on `TeamFillRotator` (`+0x288`) / `PlaylistRotator` (`+0x280`):
/// * Squad (`cmp [this+0x250], 2`): `TeamFillRotator.SetIsEnabled(true)` (0x3934ad0) + `SetSelectedItem(bCurrentSquadFill)` (0x3954d20);
/// * otherwise `SetSelectedItem(CurrentPlaylist == 1)` (Duo = "Fill", Solo = "No Fill") then `SetIsEnabled(false)` (0x39341c0);
/// * then, unless the local player is the party leader (`PartyGameState::IsLocalPlayerPartyLeader`, 0x3bd0ca0), both rotators are disabled.
/// Returns (selected index, enabled).
pub fn team_fill_rule(playlist: usize, squad_fill: usize, party_leader: bool) -> (usize, bool) {
    let (idx, en) = match playlist { 2 => (squad_fill.min(1), true), 1 => (1, false), _ => (0, false) };
    (idx, en && party_leader)
}

/// `FText::AsNumber` of an integer (default formatting options: digit grouping with ",").
fn group_digits(v: i64) -> String {
    let s = v.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 { out.push(','); }
        out.push(c);
    }
    if v < 0 { format!("-{out}") } else { out }
}

/// One drawn frame.
pub struct Frame {
    pub list: RenderList,
    /// `BackgroundBlur` regions (pixels) the backend may blur behind the UI
    pub blur: Vec<paint::BlurRegion>,
    /// rectangle (pixels) of every widget by plain widget name (first match wins)
    pub rects: HashMap<String, Rect>,
    pub tabs: Vec<(String, Rect)>,
    /// rectangle of each pad widget, in the order of `LobbyState::pads`
    pub pads: Vec<Rect>,
    /// pixel rectangle of every widget of the composed tree by widget id (for hit testing, `athena_locker::hit`)
    pub id_rects: Vec<Rect>,
    /// assets / materials / strings that could not be resolved (empty when everything was found)
    pub missing: Vec<String>,
}
impl Frame {
    pub fn rect(&self, name: &str) -> Option<Rect> { self.rects.get(name).copied() }
}

pub struct AthenaLobbyUi {
    pub ui: Ui,
    pub root: usize,
    tabs: Vec<usize>,
    tab_labels: Vec<String>,
    /// `TopTabContentWidgetSwitcher` of `AthenaTabsScreen` and, per visible tab registration, its `TabContentType` class and the composed page (pages are composed
    /// the first time their tab is selected, like the tab list creating the content widget on demand)
    switcher: usize,
    tab_content: Vec<String>,
    pages: Vec<Option<usize>>,
    /// the Locker page (`AthenaCustomizationTab_C`) once composed
    locker: Option<crate::screens::athena_locker::LockerWidgets>,
    last_hover: [Option<usize>; 2],
    /// pooled pad widgets: (pad index, is_player) -> root widget
    pad_roots: HashMap<(usize, bool), usize>,
    mats: HashMap<String, Option<Rc<slate_mat::SlateMat>>>,
    card_mats: crate::screens::athena_locker::card::CardMats,
    /// the two `PlayerEmblemAndXp` reward cards of this frame: (`Reward1Item` / `Reward2Item` widget, item)
    reward_cards: Vec<(usize, crate::screens::athena_locker::LockerItem)>,
    /// the STORE page's offer tiles once composed: (`StoreMain_MTXOffer` widget, V-Bucks it grants)
    store_offers: Vec<(usize, i64)>,
    pub composition_log: Vec<String>,
}

impl AthenaLobbyUi {
    pub fn load(install: &Path) -> Result<AthenaLobbyUi, String> {
        let store = Rc::new(Store::open(install)?);
        Self::from_store(store)
    }

    pub fn from_store(store: Rc<Store>) -> Result<AthenaLobbyUi, String> {
        let mut ui = Ui::new(store);
        let root = ui.add_class_instance(FRONTEND, None, "", json!({}), None).ok_or("cannot compose FrontEnd")?;
        // FrontEnd::InitForSubGame (Athena): AthenaTabsScreen_C pushed into MainContentStack
        let stack = ui.find_in(root, "MainContentStack").ok_or("FrontEnd has no MainContentStack")?;
        let tabs_screen = ui.add_class_instance(TABS_SCREEN, Some(stack), "PanelSlot", json!({}), None).ok_or("cannot compose AthenaTabsScreen")?;
        // the first tab content (`TabContentType` of the Lobby registration): AthenaLobby_C in the TopTabContentWidgetSwitcher
        let switcher = ui.var(tabs_screen, "TopTabContentWidgetSwitcher").or_else(|| ui.find_in(tabs_screen, "TopTabContentWidgetSwitcher")).ok_or("no TopTabContentWidgetSwitcher")?;
        let lobby_page = ui.add_class_instance(LOBBY, Some(switcher), "WidgetSwitcherSlot", json!({}), None).ok_or("cannot compose AthenaLobby")?;
        // HorizontalTabList_C: one TabButtonType (IconTabButton_C) per registration that is not bHidden
        let list = ui.var(tabs_screen, "TopTabList").or_else(|| ui.find_in(tabs_screen, "TopTabList")).ok_or("no TopTabList")?;
        let tab_box = ui.var(list, "TabButtonBox").or_else(|| ui.find_in(list, "TabButtonBox")).ok_or("no TabButtonBox")?;
        let style = ui.w[list].props.get("ButtonStyle").cloned().unwrap_or(json!(null));
        let pad = ui.w[list].props.get("TabButtonPadding").cloned().unwrap_or(json!({}));
        let regs = ui.w[list].props.get("PreregisteredTabInfoArray").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let mut tabs = vec![];
        let mut labels = vec![];
        let mut content = vec![];
        for r in regs {
            if r.get("bHidden").and_then(|b| b.as_bool()).unwrap_or(false) { continue; }
            content.push(r.get("TabContentType").and_then(|c| c.as_str()).unwrap_or("").to_owned());
            let dn = r.get("TabLabelInfo").and_then(|l| l.get("DisplayName")).cloned().unwrap_or(json!(null));
            // AthenaTabsScreen::HandleTabCreated: SetStyle(ButtonStyle-Tab-Main); ButtonText = TextToUpper(ButtonText); ShowText()
            let upper = ui.text_of(&dn).unwrap_or_default().to_uppercase();
            let inst = json!({ "Style": style, "ButtonText": null });
            let t = ui.add_class_instance(ICON_TAB_BUTTON, Some(tab_box), "HorizontalBoxSlot", json!({ "Padding": pad }), Some(inst)).ok_or("cannot compose IconTabButton")?;
            if let Some(tw) = ui.var(t, "CenterButtonTextWidget") { ui.w[tw].text = Some(upper.clone()); ui.w[tw].vis = if upper.is_empty() { Vis::Collapsed } else { Vis::SelfHitTestInvisible }; }
            tabs.push(t);
            labels.push(upper);
        }
        let mut pages = vec![None; tabs.len()];
        if let Some(p) = pages.first_mut() { *p = Some(lobby_page); }
        let mut me = AthenaLobbyUi { ui, root, tabs, tab_labels: labels, switcher, tab_content: content, pages, locker: None, last_hover: [None; 2], pad_roots: HashMap::new(), mats: HashMap::new(), card_mats: Default::default(), reward_cards: vec![], store_offers: vec![], composition_log: vec![] };
        me.reflect_input_actions()?;
        me.composition_log = me.ui.log.clone();
        Ok(me)
    }

    /// `InputReflector` (bottom bar): one `IconTextButton_C` per registered input action that is visible for mouse + keyboard.
    /// Actions registered by `AthenaLobby::InitializeInput` (Kismet): Scroll (no handler), Cancel, PlaylistChange, FillChange, AthenaNews. `RefreshInput`
    /// (Kismet) sets the handler state of Cancel (`ShouldAddCancel ? 2 : 3`), Scroll (`ShouldAddScroll ? 2 : 3`) and News (0 = Enabled); the others keep the
    /// row state of the `InputActionDataTable` (`OverrrideStateForInputType[0]`, mouse + keyboard). States: 0 Enabled, 1 Disabled, 2 Hidden, 3 HiddenAndDisabled.
    /// `ShouldAddCancel` / `ShouldAddScroll` are read as false in the idle lobby (matchmaking / scrolling lists only).
    fn reflect_input_actions(&mut self) -> Result<(), String> {
        let ui = &mut self.ui;
        let Some(refl) = ui.find_by_name("InputReflector") else { return Ok(()) };
        let Some(bbox) = ui.var(refl, "ButtonBox") else { return Ok(()) };
        let margin = ui.w[refl].props.get("DefaultButtonMargin").cloned().unwrap_or(json!({}));
        let style = ui.find_class_path("ButtonStyle-BottomBar_C");
        let Some(btn_class) = ui.find_class_path("IconTextButton_C") else { return Ok(()) };
        let table = ui.store.pkg(INPUT_ACTIONS).and_then(|p| p.named("InputActionDataTable").map(|e| e.props.clone())).unwrap_or(Value::Null);
        let handler: [(&str, u8); 5] = [("Cancel", 3), ("Scroll", 3), ("AthenaNews", 0), ("PlaylistChange", 255), ("SquadFillChange", 255)];
        for (row, hs) in handler {
            let Some(r) = table.get("Rows").and_then(|t| t.get(row)) else { continue };
            let state = if hs != 255 { hs } else {
                match r.get("OverrrideStateForInputType").and_then(|s| s.as_str()).map(|s| s.rsplit("::").next().unwrap_or(s)) { Some("Enabled") => 0, Some("Disabled") => 1, Some("Hidden") => 2, _ => 3 }
            };
            if state > 1 { continue; }
            let text = r.get("DisplayName").cloned().unwrap_or(Value::Null);
            // OnButtonAdded: SetMouseKeyboardStyle(ButtonStyle-BottomBar); AddChildToHorizontalBox -> VAlign Center, HAlign Center, padding DefaultButtonMargin
            let inst = json!({ "ButtonText": text, "Style": style });
            let slot = json!({ "HorizontalAlignment": "HAlign_Center", "VerticalAlignment": "VAlign_Center", "Padding": margin });
            ui.add_class_instance(&btn_class, Some(bbox), "HorizontalBoxSlot", slot, Some(inst)).ok_or("cannot compose a reflected input button")?;
        }
        Ok(())
    }

    /// `PlayerEmblemAndXp::Refresh` (Kismet) for `FortPublicAccountInfo.BattleRoyaleLevel`: `LevelText` = Level, `XPOwned` / `XPNeeded` = LevelXp /
    /// LevelXpForLevel (the level's `XpToNextLevel` in [`SEASON_XP_TABLE`], 0 for level 0), the `XpBar` material's `Progress` = their ratio (0 when nothing is
    /// needed: `Divide_FloatFloat` by zero is 0). The next two `GetNextSeasonChaseReward`s (table rows above the level with a `ChaseRewardTemplateId`) go
    /// through `SetupReward`: the level under "LVL", the item card, the box collapsed without a reward; `LevelRewardsVB` collapsed when there is none;
    /// `NextRewardsText` "REWARD" / "REWARDS". Not done: the max-level branch ("MAX" in `XPOwned`, `XPNeeded` collapsed).
    fn hook_emblem(&mut self, st: &LobbyState) {
        self.reward_cards.clear();
        let Some(root) = self.ui.find_by_name("PlayerEmblemAndXp") else { return };
        let mut rows: Vec<(i64, i64, String)> = self.ui.store.pkg(SEASON_XP_TABLE)
            .and_then(|p| p.named("SeasonXpTable").and_then(|e| e.props.get("Rows")).and_then(|r| r.as_object()).map(|m| m.values()
                .map(|v| (v["Level"].as_i64().unwrap_or(0), v["XpToNextLevel"].as_i64().unwrap_or(0), v["ChaseRewardTemplateId"].as_str().unwrap_or("").to_owned())).collect()))
            .unwrap_or_default();
        rows.sort_by_key(|r| r.0);
        let needed = rows.iter().find(|r| r.0 == st.br_level).map_or(0, |r| r.1);
        if let Some(t) = self.ui.var(root, "LevelText") { self.ui.w[t].text = Some(st.br_level.to_string()); }
        if let Some(t) = self.ui.var(root, "XPOwned") { self.ui.w[t].text = Some(group_digits(st.br_level_xp)); }
        if let Some(t) = self.ui.var(root, "XPNeeded") { self.ui.w[t].text = Some(group_digits(needed)); }
        if let Some(b) = self.ui.var(root, "XpBar") { self.ui.w[b].mat_scalars = vec![("Progress".to_owned(), if needed > 0 { st.br_level_xp as f32 / needed as f32 } else { 0.0 })]; }
        let next: Vec<(i64, String)> = rows.iter().filter(|r| r.0 > st.br_level && !r.2.is_empty()).take(2).map(|r| (r.0, r.2.clone())).collect();
        for (k, (hb, lt, it)) in [("Reward1HB", "Reward1LevelText", "Reward1Item"), ("Reward2HB", "Reward2LevelText", "Reward2Item")].into_iter().enumerate() {
            let reward = next.get(k).and_then(|(lvl, tpl)| self.reward_item(tpl).map(|i| (*lvl, i)));
            if let Some(v) = self.ui.var(root, hb) { self.ui.w[v].vis = if reward.is_some() { Vis::Visible } else { Vis::Collapsed }; }
            let Some((lvl, item)) = reward else { continue };
            if let Some(t) = self.ui.var(root, lt) { self.ui.w[t].text = Some(lvl.to_string()); }
            if let Some(c) = self.ui.var(root, it) {
                if !crate::screens::athena_locker::card::is_card(&self.ui, c) { crate::screens::athena_locker::card::make_card_leaf(&mut self.ui, c, "XS"); }
                self.reward_cards.push((c, item));
            }
        }
        if let Some(v) = self.ui.var(root, "LevelRewardsVB") { self.ui.w[v].vis = if next.is_empty() { Vis::Collapsed } else { Vis::Visible }; }
        if let Some(t) = self.ui.var(root, "NextRewardsText") {
            let (key, text) = if next.len() > 1 { ("4911B8E343131983240BF6BED151C0A3", "REWARDS") } else { ("06CEE53A4DE130F3AAB5D38B00B536C2", "REWARD") };
            self.ui.w[t].text = self.ui.text_of(&json!({"key": key, "namespace": "[F5CB7F194AC4C965DAF989B6538A0C1A]", "text": text}));
        }
    }

    /// The STORE page with its offers read (`OnStartReadingOffers`, one `OnMtxOfferGenerated` per offer, `OnOffersGenerated`): `SwitcherItemsProgress` on
    /// `VboxOffers`, `OverlayInstructions` collapsed (`ShowUpsellUI` false), and per pack of [`VBUCKS_PACKS`] a `StoreMain_MTXOffer` in
    /// `OffersHorizontalScrollBox` (slot padding 8 / 0 / 8 / 0, `AddOffer`) set up as `InitOffer` does for a V-Bucks offer without bonus or sale:
    /// `TextOfferName`, `TextOfferDisplayPrice` / `TextOriginalPrice`, `CommonText_BaseQuantity`, `KeyArt` = the `DA_MtxPack<n>` `TileImage`, `BaseColor` =
    /// its `Background`, `SpotHighlight` at half opacity, `BonusCurrencySB` / `OverlaySalePrice` collapsed. Composed once. Not done: the `OverlayGradient`
    /// material colours (`RGBA0` / `RGBA1`), the hover animations, the scroll bar.
    fn hook_store(&mut self) {
        if !self.store_offers.is_empty() { return; }
        let Some(page) = self.tab_content.iter().position(|c| c == STORE_MAIN).and_then(|i| self.pages.get(i).copied().flatten()) else { return };
        if let Some(sw) = self.ui.var(page, "SwitcherItemsProgress") {
            let vb = self.ui.var(page, "VboxOffers");
            let idx = vb.and_then(|v| self.ui.w[sw].kids.iter().position(|&k| k == v)).unwrap_or(0);
            self.ui.w[sw].props["ActiveWidgetIndex"] = json!(idx);
        }
        if let Some(o) = self.ui.var(page, "OverlayInstructions") { self.ui.w[o].vis = Vis::Collapsed; }
        let Some(sb) = self.ui.var(page, "OffersHorizontalScrollBox") else { self.composition_log.push("STORE: no OffersHorizontalScrollBox".into()); return };
        for (amount, price) in VBUCKS_PACKS {
            let slot = json!({ "Padding": { "Left": 8.0, "Top": 0.0, "Right": 8.0, "Bottom": 0.0 } });
            let Some(o) = self.ui.add_class_instance(MTX_OFFER, Some(sb), "ScrollBoxSlot", slot, None) else { self.composition_log.push("STORE: cannot compose StoreMain_MTXOffer".into()); return };
            for (n, t) in [("TextOfferName", format!("{amount} V-Bucks")), ("TextOfferDisplayPrice", price.to_owned()), ("TextOriginalPrice", price.to_owned()), ("CommonText_BaseQuantity", group_digits(amount))] {
                if let Some(i) = self.ui.var(o, n) { self.ui.w[i].text = Some(t); }
            }
            for n in ["BonusCurrencySB", "OverlaySalePrice"] { if let Some(i) = self.ui.var(o, n) { self.ui.w[i].vis = Vis::Collapsed; } }
            if let Some(i) = self.ui.var(o, "SpotHighlight") {
                let c = self.ui.w[i].props.get("ColorAndOpacity").and_then(|v| v.as_array()).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(1.0)).collect::<Vec<_>>()).filter(|a| a.len() == 4).unwrap_or(vec![1.0; 4]);
                self.ui.w[i].props["ColorAndOpacity"] = json!([c[0], c[1], c[2], c[3] * 0.5]);
            }
            let da = self.ui.store.pkg(&format!("/Game/Catalog/DisplayAssets/DA_MtxPack{amount}")).and_then(|p| p.named(&format!("DA_MtxPack{amount}")).map(|e| e.props.clone()));
            if let Some(da) = da {
                if let (Some(i), Some(b)) = (self.ui.var(o, "KeyArt"), da.get("TileImage").and_then(styles::Brush::from_json)) { self.ui.w[i].brush = Some(b); }
                // `BaseColor` serializes no brush: a UMG image's default `FSlateBrush` (DrawAs Image, no resource) is a plain box in its colour
                if let (Some(i), Some(c)) = (self.ui.var(o, "BaseColor"), da.get("Background")) {
                    self.ui.w[i].props["ColorAndOpacity"] = c.clone();
                    if self.ui.w[i].brush.is_none() { self.ui.w[i].brush = Some(styles::Brush { draw: styles::DrawAs::Image, image_size: [32.0, 32.0], margin: [0.0; 4], tint: [1.0; 4], resource: None, flip_x: false, uv_region: None }); }
                }
            } else { self.composition_log.push(format!("STORE: no DA_MtxPack{amount}")); }
            self.store_offers.push((o, amount));
        }
    }

    /// The STORE offer tiles shown in `frame`: (V-Bucks, rectangle in pixels).
    pub fn store_pack_rects(&self, frame: &Frame) -> Vec<(i64, Rect)> {
        self.store_offers.iter().filter(|(id, _)| crate::screens::athena_locker::card::effectively_visible(&self.ui, *id)).filter_map(|(id, a)| frame.id_rects.get(*id).map(|r| (*a, *r))).collect()
    }

    /// The V-Bucks of the STORE offer tile under `(x, y)` (pixels of `frame`), when the STORE page is the one shown.
    pub fn store_pack_at(&self, frame: &Frame, x: f32, y: f32) -> Option<i64> {
        self.store_offers.iter().find(|(id, _)| crate::screens::athena_locker::card::effectively_visible(&self.ui, *id) && frame.id_rects.get(*id).is_some_and(|r| r.contains(x, y))).map(|(_, a)| *a)
    }

    /// The card of a season reward `ChaseRewardTemplateId` (`Type:name`): a banner icon (row of `/Game/Banners/BannerIcons`, its `SmallImage`) or an Athena
    /// cosmetic (its item definition's `Rarity` and `SmallPreviewImage`). Unset rarity is the `FortItemDefinition` default `Ordinary` (Uncommon, the green
    /// frame of the real panel); a banner icon has no rarity and gets the same card.
    fn reward_item(&self, template: &str) -> Option<crate::screens::athena_locker::LockerItem> {
        let (ty, name) = template.split_once(':')?;
        if ty == "HomebaseBannerIcon" {
            let pkg = self.ui.store.pkg("/Game/Banners/BannerIcons")?;
            let rows = pkg.named("BannerIcons")?.props.get("Rows")?.as_object()?;
            let (id, row) = rows.iter().find(|(k, _)| k.eq_ignore_ascii_case(name))?;
            let icon = row.get("SmallImage").and_then(|v| v.as_str()).map(str::to_owned);
            let title = row.get("DisplayName").and_then(|v| self.ui.text_of(v)).unwrap_or_else(|| id.clone());
            return Some(crate::screens::athena_locker::LockerItem { id: id.clone(), name: title, rarity: 1, icon });
        }
        let folder = match ty { "AthenaGlider" => "Gliders", "AthenaPickaxe" => "Pickaxes", "AthenaCharacter" => "Characters", "AthenaDance" => "Dances", _ => return None };
        let pkg = self.ui.store.pkg(&format!("/Game/Athena/Items/Cosmetics/{folder}/{name}"))?;
        let def = pkg.exports.iter().find(|e| e.name.eq_ignore_ascii_case(name))?;
        let rarity = def.props.get("Rarity").and_then(|v| v.as_str()).map(|s| s.rsplit("::").next().unwrap_or(s)).and_then(|r| RARITY_NAMES.iter().position(|n| *n == r)).unwrap_or(1);
        let icon = def.props.get("SmallPreviewImage").and_then(|v| v.as_str()).filter(|s| s.starts_with('/')).map(str::to_owned);
        let title = def.props.get("DisplayName").and_then(|v| self.ui.text_of(v)).unwrap_or_else(|| def.name.clone());
        Some(crate::screens::athena_locker::LockerItem { id: def.name.clone(), name: title, rarity, icon })
    }

    pub fn tab_labels(&self) -> &[String] { &self.tab_labels }
    /// How many new item cards one `draw` may bake (see `athena_locker::card::CardMats`); `usize::MAX` for captures.
    pub fn set_card_budget(&mut self, n: usize) { self.card_mats.max_per_frame = n; }
    /// Some item cards were not baked yet this frame (budget): draw again.
    pub fn cards_pending(&self) -> bool { self.card_mats.pending }
    /// The tab button widgets (one per visible tab registration, in order).
    pub fn tab_widgets(&self) -> &[usize] { &self.tabs }
    /// The Locker page once it has been composed (first time its tab is selected).
    pub fn locker(&self) -> Option<&crate::screens::athena_locker::LockerWidgets> { self.locker.as_ref() }
    /// Content class path (`TabContentType`) of a visible tab.
    pub fn tab_content(&self, i: usize) -> Option<&str> { self.tab_content.get(i).map(|s| s.as_str()) }
    /// The composed page widget of a tab (None until it was selected, or when its class could not be composed).
    pub fn page(&self, i: usize) -> Option<usize> { self.pages.get(i).copied().flatten() }

    /// Compose the content widget of tab `i` into `TopTabContentWidgetSwitcher` the first time it is needed (`FortTabListWidgetBase` creates the
    /// `TabContentType` widget of a registration on demand and the switcher activates it).
    pub fn ensure_page(&mut self, i: usize) {
        if i >= self.pages.len() || self.pages[i].is_some() { return; }
        let class = self.tab_content[i].clone();
        if class == crate::screens::athena_locker::TAB_CLASS {
            if let Some(lw) = crate::screens::athena_locker::LockerWidgets::install(&mut self.ui, self.switcher) { self.pages[i] = Some(lw.tab); self.locker = Some(lw); }
            return;
        }
        let id = self.ui.add_class_instance(&class, Some(self.switcher), "WidgetSwitcherSlot", json!({}), None);
        if id.is_none() { self.composition_log.push(format!("tab {i}: cannot compose {class}")); }
        self.pages[i] = id;
    }

    fn apply_state(&mut self, uic: &mut UiContext, st: &LobbyState, viewport: [f32; 2], scale: f32) {
        // the previous frame's hover / press overlay is undone first (the managed states below are reassigned every frame)
        for id in self.last_hover.into_iter().flatten() { if self.ui.w[id].btn_state != BtnState::Disabled { self.ui.w[id].btn_state = BtnState::Normal; self.ui.refresh_button_text(id); } }
        // the tab list activates the page of the selected tab in the content switcher
        self.ensure_page(st.selected_tab);
        let active = self.pages.get(st.selected_tab).copied().flatten().and_then(|pg| self.ui.w[self.switcher].kids.iter().position(|&k| k == pg));
        self.ui.w[self.switcher].props["ActiveWidgetIndex"] = json!(active.map_or(9999, |i| i as i64));
        if self.tab_content.get(st.selected_tab).is_some_and(|c| c == crate::screens::athena_locker::TAB_CLASS) {
            if let Some(l) = self.locker.as_mut() { l.apply(&mut self.ui, uic, &st.locker, viewport, scale); }
        }
        if self.tab_content.get(st.selected_tab).is_some_and(|c| c == STORE_MAIN) { self.hook_store(); }
        let locres = self.ui.store.locres();
        let find = |ui: &Ui, n: &str| ui.find_by_name(n);
        let miss = |ui: &Ui, ns: &str, key: &str| { let m = format!("locres miss: {ns} / {key}"); let mut u = ui.unresolved.borrow_mut(); if !u.contains(&m) { u.push(m); } };
        for (i, &t) in self.tabs.iter().enumerate() {
            let state = if i == st.selected_tab { if st.hovered_tab == Some(i) { BtnState::SelectedHovered } else { BtnState::Selected } } else if st.hovered_tab == Some(i) { BtnState::Hovered } else { BtnState::Normal };
            self.ui.w[t].btn_state = state;
            self.ui.refresh_button_text(t);
        }
        // matchmaking rotators (no fallback strings: a failed lookup shows nothing and is reported)
        if let Some(pr) = find(&self.ui, "PlaylistRotator") {
            let ns = "Fortnite.FortAthenaMatchmakingWidget";
            let key = ["SquadPlaylistSolo", "SquadPlaylistDuo", "SquadPlaylistSquad"][st.playlist.min(2)];
            let label = match locres.as_ref().and_then(|l| l.get(ns, key)) { Some(s) => s.to_owned(), None => { miss(&self.ui, ns, key); String::new() } };
            if let Some(t) = self.ui.var(pr, "MyText") { self.ui.w[t].text = Some(label); }
        }
        if let Some(fr) = find(&self.ui, "TeamFillRotator") {
            // SetAutoFillOptions: PopulateTextLabels(["No Fill", "Fill"]) (FText literals of the Kismet, ns [570C64F3...])
            let ns = "[570C64F344756CC8FFA9A3B51340E2A4]";
            let (fill_idx, fill_enabled) = team_fill_rule(st.playlist, st.team_fill, st.party_leader);
            let key = if fill_idx == 0 { "5FB65AF549F646DD0AB3AAA5E705C869" } else { "B5C6FB4943BBF71C5310128DBF9C6968" };
            let label = match locres.as_ref().and_then(|l| l.get(ns, key)) { Some(s) => s.to_owned(), None => { miss(&self.ui, ns, key); String::new() } };
            if let Some(t) = self.ui.var(fr, "MyText") { self.ui.w[t].text = Some(label); }
            // SetIsEnabled(false): CommonButton state Disabled (own disabled brush / text styles) and the Slate disabled effect on the subtree
            self.ui.w[fr].enabled = fill_enabled;
            self.ui.w[fr].btn_state = if fill_enabled { BtnState::Normal } else { BtnState::Disabled };
        }
        if let Some(pr) = find(&self.ui, "PlaylistRotator") {
            self.ui.w[pr].enabled = st.party_leader;
            self.ui.w[pr].btn_state = if st.party_leader { BtnState::Normal } else { BtnState::Disabled };
        }
        // MTXButton.Amount.SetCurrentValue(Conv_IntToFloat(MtxBalance)); NumericType Number -> FText::AsNumber (digit grouping)
        if let Some(m) = find(&self.ui, "MTXButton") {
            if let Some(a) = self.ui.var(m, "Amount") { self.ui.w[a].text = Some(group_digits(st.mtx_balance)); }
        }
        self.hook_emblem(st);
        if let Some(pp) = find(&self.ui, "PlayerPanel") { self.ui.w[pp].vis = if st.player_panel { Vis::SelfHitTestInvisible } else { Vis::Hidden }; }
        if let Some(pb) = find(&self.ui, "PlayButton") { self.ui.w[pb].btn_state = if st.play_hovered { BtnState::Hovered } else { BtnState::Normal }; }
        // pointer overlay: `UCommonButton` hovered / pressed state (selected buttons keep their selected variants)
        self.last_hover = [st.hover_widget, st.press_widget];
        for (id, pressed) in [(st.hover_widget, false), (st.press_widget, true)] {
            let Some(id) = id.filter(|&i| i < self.ui.w.len()) else { continue };
            let cur = self.ui.w[id].btn_state;
            if cur == BtnState::Disabled || !self.ui.w[id].enabled { continue; }
            let sel = matches!(cur, BtnState::Selected | BtnState::SelectedHovered | BtnState::SelectedPressed);
            self.ui.w[id].btn_state = match (sel, pressed) { (false, false) => BtnState::Hovered, (false, true) => BtnState::Pressed, (true, false) => BtnState::SelectedHovered, (true, true) => BtnState::SelectedPressed };
            self.ui.refresh_button_text(id);
        }
    }

    /// Pad roots for this frame (composed once per slot, reused), with their anchors in Slate units.
    fn prepare_pads(&mut self, st: &LobbyState, scale: f32) -> Vec<(usize, [f32; 2], [f32; 2])> {
        let mut out = vec![];
        for (i, p) in st.pads.iter().enumerate() {
            let player = matches!(p.kind, PadKind::Player { .. });
            let id = match self.pad_roots.get(&(i, player)) {
                Some(&id) => id,
                None => {
                    let class = if player { PAD_TOP } else { PAD_ADD };
                    let Some(id) = self.ui.add_class_instance(class, None, "", json!({}), None) else { continue };
                    self.pad_roots.insert((i, player), id);
                    id
                }
            };
            if let PadKind::Player { name, leader, ready } = &p.kind { self.ui.hook_pad_top(id, name.as_deref(), *leader, *ready); }
            out.push((id, [p.x / scale, p.y / scale], p.pivot));
        }
        out
    }

    /// Lay out and paint the screen for a `w` x `h` pixel viewport (transparent: nothing is drawn behind the widgets).
    pub fn draw(&mut self, uic: &mut UiContext, w: f32, h: f32, st: &LobbyState) -> Frame {
        let scale = crate::layout::dpi_scale(w, h);
        self.card_mats.baked = 0;
        self.card_mats.pending = false;
        self.apply_state(uic, st, [w / scale, h / scale], scale);
        let pads = self.prepare_pads(st, scale);
        let lay = layout::run(&mut self.ui, uic, self.root, [w / scale, h / scale], scale, &pads);
        let px = |r: [f32; 4]| Rect::new(r[0] * scale, r[1] * scale, r[2] * scale, r[3] * scale);
        let id_rects: Vec<Rect> = lay.rect.iter().map(|r| px(*r)).collect();
        let mut p = paint::Painter { c: layout::Ctx { ui: &mut self.ui, uic, lay }, out: RenderList::new(), mats: &mut self.mats, blur: vec![], missing: vec![], scale, disabled: false };
        p.paint(self.root, paint::Tf::ID, [1.0; 4]);
        for &(id, _, _) in &pads { p.paint(id, paint::Tf::ID, [1.0; 4]); }
        // the native item cards of the Locker (slot buttons and picker tiles) are painted over their (empty) `FortMultiSizeItemCard` rectangles
        if let Some(l) = self.locker.as_ref() { l.paint_cards(&*p.c.ui, &mut *p.c.uic, &mut self.card_mats, &mut p.out, &id_rects, &mut p.missing); }
        // the season reward cards of `PlayerEmblemAndXp` (same native card)
        for (id, item) in &self.reward_cards {
            if !crate::screens::athena_locker::card::effectively_visible(&*p.c.ui, *id) { continue; }
            let spec = crate::screens::athena_locker::card::CardSpec { widget: *id, slot: crate::screens::athena_locker::Slot::Glider, item: item.clone(), clip: None };
            crate::screens::athena_locker::card::draw_card(&*p.c.ui, &mut *p.c.uic, &mut self.card_mats, &mut p.out, id_rects[*id], &spec, 1.0, &mut p.missing);
        }
        let (list, blur, mut missing) = (std::mem::take(&mut p.out), std::mem::take(&mut p.blur), std::mem::take(&mut p.missing));
        let lay = p.c.lay;
        missing.extend(self.ui.unresolved.borrow().iter().cloned());
        let mut rects = HashMap::new();
        for wd in &self.ui.w { if wd.id < lay.rect.len() { rects.entry(wd.name.clone()).or_insert(px(lay.rect[wd.id])); } }
        let tabs = self.tabs.iter().zip(&self.tab_labels).map(|(&t, n)| (n.clone(), px(lay.rect[t]))).collect();
        let pad_rects = pads.iter().map(|&(id, _, _)| px(lay.rect[id])).collect();
        Frame { list, blur, rects, tabs, pads: pad_rects, id_rects, missing }
    }

    /// Text dump of the composed tree with arranged rectangles (Slate units) for a viewport.
    pub fn dump(&mut self, uic: &mut UiContext, w: f32, h: f32, st: &LobbyState) -> String {
        let scale = crate::layout::dpi_scale(w, h);
        self.apply_state(uic, st, [w / scale, h / scale], scale);
        let pads = self.prepare_pads(st, scale);
        let lay = layout::run(&mut self.ui, uic, self.root, [w / scale, h / scale], scale, &pads);
        let mut s = String::new();
        self.ui.dump(self.root, &mut s, 0, Some(&lay.rect));
        for &(id, _, _) in &pads { self.ui.dump(id, &mut s, 0, Some(&lay.rect)); }
        s
    }
}

