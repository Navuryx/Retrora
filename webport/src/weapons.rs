#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ammo {
    Light,
    Medium,
    Shells,
}

impl Ammo {
    pub const ALL: [Ammo; 3] = [Ammo::Light, Ammo::Medium, Ammo::Shells];

    pub fn name(self) -> &'static str {
        match self {
            Ammo::Light => "Light ammo",
            Ammo::Medium => "Medium ammo",
            Ammo::Shells => "Shells",
        }
    }

    fn index(self) -> usize {
        match self {
            Ammo::Light => 0,
            Ammo::Medium => 1,
            Ammo::Shells => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WeaponKind {
    Pickaxe,
    AssaultRifle,
    Shotgun,
    Pistol,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stats {
    pub name: &'static str,
    pub asset: &'static str,
    pub damage: f32,
    pub rate: f32,
    pub magazine: u32,
    pub reload: f32,
    pub range: f32,
    pub full_damage_range: f32,
    pub min_damage_factor: f32,
    pub ammo: Option<Ammo>,
    pub automatic: bool,
}

impl WeaponKind {
    pub const GUNS: [WeaponKind; 3] = [WeaponKind::AssaultRifle, WeaponKind::Shotgun, WeaponKind::Pistol];

    pub fn stats(self) -> Stats {
        match self {
            WeaponKind::Pickaxe => Stats {
                name: "Pickaxe",
                asset: "WID_Harvest_Pickaxe_Athena_C_T01",
                damage: 20.0,
                rate: 1.6,
                magazine: 0,
                reload: 0.0,
                range: 260.0,
                full_damage_range: 260.0,
                min_damage_factor: 1.0,
                ammo: None,
                automatic: true,
            },
            WeaponKind::AssaultRifle => Stats {
                name: "Assault Rifle",
                asset: "WID_Assault_Auto_Athena_C_Ore_T02",
                damage: 32.0,
                rate: 5.5,
                magazine: 30,
                reload: 2.3,
                range: 25_000.0,
                full_damage_range: 5_000.0,
                min_damage_factor: 0.6,
                ammo: Some(Ammo::Medium),
                automatic: true,
            },
            WeaponKind::Shotgun => Stats {
                name: "Pump Shotgun",
                asset: "WID_Shotgun_Standard_Athena_C_Ore_T03",
                damage: 90.0,
                rate: 0.7,
                magazine: 5,
                reload: 4.84,
                range: 2_500.0,
                full_damage_range: 600.0,
                min_damage_factor: 0.25,
                ammo: Some(Ammo::Shells),
                automatic: false,
            },
            WeaponKind::Pistol => Stats {
                name: "Pistol",
                asset: "WID_Pistol_SemiAuto_Athena_C_Ore_T02",
                damage: 23.0,
                rate: 6.75,
                magazine: 16,
                reload: 1.54,
                range: 15_000.0,
                full_damage_range: 3_000.0,
                min_damage_factor: 0.6,
                ammo: Some(Ammo::Light),
                automatic: false,
            },
        }
    }

    pub fn from_asset(asset: &str) -> Option<WeaponKind> {
        let a = asset.to_ascii_lowercase();
        if a.contains("assault") {
            Some(WeaponKind::AssaultRifle)
        } else if a.contains("shotgun") {
            Some(WeaponKind::Shotgun)
        } else if a.contains("pistol") {
            Some(WeaponKind::Pistol)
        } else if a.contains("harvest") || a.contains("pickaxe") {
            Some(WeaponKind::Pickaxe)
        } else {
            None
        }
    }
}

impl Stats {
    pub fn damage_at(&self, distance: f32) -> f32 {
        if distance > self.range {
            return 0.0;
        }
        if distance <= self.full_damage_range {
            return self.damage;
        }
        let t = (distance - self.full_damage_range) / (self.range - self.full_damage_range).max(1.0);
        self.damage * (1.0 - t * (1.0 - self.min_damage_factor))
    }

    pub fn ammo_pack(&self) -> u32 {
        match self.ammo {
            Some(Ammo::Shells) => 10,
            Some(Ammo::Light) => 30,
            Some(Ammo::Medium) => 30,
            None => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub kind: WeaponKind,
    pub loaded: u32,
}

pub const SLOTS: usize = 5;

#[derive(Clone, Debug, PartialEq)]
pub struct Inventory {
    pub slots: [Option<Slot>; SLOTS],
    pub selected: usize,
    pub ammo: [u32; 3],
    pub cooldown: f32,
    pub reloading: f32,
    /// Shots use no ammo (the admin's infinite ammo).
    pub infinite: bool,
}

impl Default for Inventory {
    fn default() -> Self {
        Inventory { slots: [None; SLOTS], selected: 0, ammo: [0; 3], cooldown: 0.0, reloading: 0.0, infinite: false }
    }
}

impl Inventory {
    pub fn current(&self) -> WeaponKind {
        self.slot().map(|s| s.kind).unwrap_or(WeaponKind::Pickaxe)
    }

    pub fn slot(&self) -> Option<&Slot> {
        self.selected.checked_sub(1).and_then(|i| self.slots[i].as_ref())
    }

    fn slot_mut(&mut self) -> Option<&mut Slot> {
        self.selected.checked_sub(1).and_then(move |i| self.slots[i].as_mut())
    }

    pub fn reserve(&self, ammo: Ammo) -> u32 {
        self.ammo[ammo.index()]
    }

    pub fn add_ammo(&mut self, ammo: Ammo, count: u32) {
        let slot = &mut self.ammo[ammo.index()];
        *slot = slot.saturating_add(count).min(999);
    }

    pub fn select(&mut self, index: usize) {
        if index <= SLOTS && index != self.selected {
            self.selected = index;
            self.reloading = 0.0;
            self.cooldown = self.cooldown.max(0.2);
        }
    }

    pub fn cycle(&mut self, step: i32) {
        let filled: Vec<usize> = std::iter::once(0).chain((1..=SLOTS).filter(|&i| self.slots[i - 1].is_some())).collect();
        let at = filled.iter().position(|&i| i == self.selected).unwrap_or(0) as i32;
        let next = (at + step).rem_euclid(filled.len() as i32) as usize;
        self.select(filled[next]);
    }

    pub fn add_weapon(&mut self, kind: WeaponKind) -> Option<Slot> {
        let fresh = Slot { kind, loaded: kind.stats().magazine };
        if let Some(i) = self.slots.iter().position(|s| s.is_none()) {
            self.slots[i] = Some(fresh);
            if self.selected == 0 {
                self.select(i + 1);
            }
            return None;
        }
        let i = self.selected.checked_sub(1).unwrap_or(0);
        let dropped = self.slots[i].replace(fresh);
        self.select(i + 1);
        dropped
    }

    pub fn reload(&mut self) {
        let Some(slot) = self.slot().copied() else { return };
        let stats = slot.kind.stats();
        let Some(ammo) = stats.ammo else { return };
        if self.reloading <= 0.0 && slot.loaded < stats.magazine && self.reserve(ammo) > 0 {
            self.reloading = stats.reload;
        }
    }

    pub fn tick(&mut self, dt: f32) {
        self.cooldown = (self.cooldown - dt).max(0.0);
        if self.reloading <= 0.0 {
            return;
        }
        self.reloading -= dt;
        if self.reloading > 0.0 {
            return;
        }
        self.reloading = 0.0;
        let Some(slot) = self.slot().copied() else { return };
        let stats = slot.kind.stats();
        let Some(ammo) = stats.ammo else { return };
        let moved = (stats.magazine - slot.loaded).min(self.reserve(ammo));
        self.ammo[ammo.index()] -= moved;
        if let Some(s) = self.slot_mut() {
            s.loaded += moved;
        }
    }

    pub fn try_fire(&mut self) -> Option<Stats> {
        let stats = self.current().stats();
        if self.cooldown > 0.0 || self.reloading > 0.0 {
            return None;
        }
        if stats.ammo.is_some() && !self.infinite {
            let loaded = self.slot().map(|s| s.loaded).unwrap_or(0);
            if loaded == 0 {
                self.reload();
                return None;
            }
            if let Some(s) = self.slot_mut() {
                s.loaded -= 1;
            }
        }
        self.cooldown = 1.0 / stats.rate;
        Some(stats)
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn along(origin: [f32; 3], dir: [f32; 3], t: f32) -> [f32; 3] {
    [origin[0] + dir[0] * t, origin[1] + dir[1] * t, origin[2] + dir[2] * t]
}

pub fn ray_capsule(origin: [f32; 3], dir: [f32; 3], max: f32, foot: [f32; 3], height: f32, radius: f32) -> Option<f32> {
    let a = [foot[0], foot[1], foot[2] + radius];
    let axis = [0.0, 0.0, (height - 2.0 * radius).max(0.0)];
    let span = sub(a, origin);
    let (dd, da, aa) = (dot(dir, dir), dot(dir, axis), dot(axis, axis));
    let (ds, as_) = (dot(dir, span), dot(axis, span));
    let denom = dd * aa - da * da;
    let mut t = if denom.abs() > 1e-6 { (ds * aa - da * as_) / denom } else { ds / dd };
    t = t.clamp(0.0, max);
    let mut u = if aa > 0.0 { ((da * t - as_) / aa).clamp(0.0, 1.0) } else { 0.0 };
    t = ((dot(dir, along(a, axis, u)) - dot(dir, origin)) / dd).clamp(0.0, max);
    if aa > 0.0 {
        u = ((dot(axis, along(origin, dir, t)) - dot(axis, a)) / aa).clamp(0.0, 1.0);
    }
    let gap = sub(along(origin, dir, t), along(a, axis, u));
    if dot(gap, gap) > radius * radius {
        return None;
    }
    let back = (radius * radius - dot(gap, gap)).max(0.0).sqrt();
    Some((t - back).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firing_spends_the_magazine_and_reloading_refills_it_from_the_reserve() {
        let mut inv = Inventory::default();
        assert_eq!(inv.current(), WeaponKind::Pickaxe);
        assert!(inv.try_fire().is_some());
        assert_eq!(inv.add_weapon(WeaponKind::Pistol), None);
        assert_eq!((inv.selected, inv.current()), (1, WeaponKind::Pistol));
        inv.tick(1.0);
        for _ in 0..16 {
            assert!(inv.try_fire().is_some());
            inv.tick(1.0);
        }
        assert!(inv.try_fire().is_none(), "an empty magazine with no reserve cannot fire");
        inv.add_ammo(Ammo::Light, 10);
        inv.reload();
        inv.tick(0.5);
        assert_eq!(inv.slot().unwrap().loaded, 0);
        inv.tick(2.0);
        assert_eq!((inv.slot().unwrap().loaded, inv.reserve(Ammo::Light)), (10, 0));
    }

    #[test]
    fn a_full_inventory_swaps_the_held_weapon() {
        let mut inv = Inventory::default();
        for _ in 0..SLOTS {
            inv.add_weapon(WeaponKind::Pistol);
        }
        inv.select(3);
        assert_eq!(inv.add_weapon(WeaponKind::Shotgun).map(|s| s.kind), Some(WeaponKind::Pistol));
        assert_eq!(inv.current(), WeaponKind::Shotgun);
        inv.cycle(1);
        assert_eq!(inv.selected, 4);
        inv.select(5);
        inv.cycle(1);
        assert_eq!(inv.selected, 0);
    }

    #[test]
    fn damage_falls_off_with_distance() {
        let s = WeaponKind::Shotgun.stats();
        assert_eq!(s.damage_at(300.0), 90.0);
        assert!((s.damage_at(2_500.0) - 22.5).abs() < 0.01);
        assert_eq!(s.damage_at(3_000.0), 0.0);
        assert_eq!(WeaponKind::from_asset("WID_Assault_Auto_Athena_C_Ore_T02"), Some(WeaponKind::AssaultRifle));
    }

    #[test]
    fn a_ray_hits_a_capsule_it_passes_through_and_misses_one_beside_it() {
        let foot = [1000.0, 0.0, 0.0];
        let hit = ray_capsule([0.0, 0.0, 100.0], [1.0, 0.0, 0.0], 5000.0, foot, 180.0, 40.0).unwrap();
        assert!((hit - 960.0).abs() < 1.0, "{hit}");
        assert!(ray_capsule([0.0, 100.0, 100.0], [1.0, 0.0, 0.0], 5000.0, foot, 180.0, 40.0).is_none());
        assert!(ray_capsule([0.0, 0.0, 100.0], [1.0, 0.0, 0.0], 500.0, foot, 180.0, 40.0).is_none(), "out of range");
        assert!(ray_capsule([0.0, 0.0, 400.0], [1.0, 0.0, 0.0], 5000.0, foot, 180.0, 40.0).is_none(), "over its head");
    }
}
