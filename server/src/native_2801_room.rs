use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use crate::bots::Player;
use crate::native_2801_bots::{BotView, HeliosBots, Outcome, StormView, DRAWN_PER_LANDING, LANDED_ABOVE_GROUND, NEAR_LIMIT};

const STALE_SECS: f32 = 8.0;
const MAX_SEATS: usize = 100;
const DEFAULT_SPAWN: [f32; 3] = [137_489.0, -240_881.0, 616.0];
const MAX_HITS_PER_POSE: usize = 8;
const MAX_DAMAGE_PER_POSE: f32 = 600.0;

#[derive(Clone, Debug)]
pub struct Peer {
    pub id: u32,
    pub name: String,
    pub pos: [f32; 3],
    pub yaw: f32,
}

/// What the VPS bot match tells one player: the bots near them, the counts, and what bots did to them since their last pose.
#[derive(Clone, Debug)]
pub struct BotFeed {
    pub match_id: String,
    pub near: Vec<BotView>,
    pub others_alive: usize,
    pub total: usize,
    pub damage: f32,
    pub shots: u32,
    pub kills: u32,
    pub boss_kills: u32,
    pub roster: [usize; 5],
    pub storm: Option<StormView>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub others: Vec<Peer>,
    pub bots: Option<BotFeed>,
}

struct Seat {
    player: u32,
    name: String,
    pos: [f32; 3],
    yaw: f32,
    last_seen: Instant,
    alive: bool,
    landed: bool,
    pending_damage: f32,
    pending_shots: u32,
    pending_kills: u32,
    pending_boss_kills: u32,
}

struct Room {
    next_id: u32,
    seats: HashMap<String, Seat>,
    opened: Instant,
    bots: Option<HeliosBots>,
}

static ROOM: OnceLock<Mutex<HashMap<String, Room>>> = OnceLock::new();

fn room_slot() -> &'static Mutex<HashMap<String, Room>> {
    ROOM.get_or_init(|| Mutex::new(HashMap::new()))
}

fn expire(room: &mut Room) {
    room.seats.retain(|_, seat| seat.last_seen.elapsed().as_secs_f32() <= STALE_SECS);
}

fn mode_key(playlist: Option<&str>) -> String {
    let name = playlist.unwrap_or("playlist_defaultsolo").trim().to_ascii_lowercase();
    if name.len() <= 64 && name.starts_with("playlist_") && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        name
    } else {
        "playlist_defaultsolo".to_string()
    }
}

fn zero_build_mode(mode: &str) -> bool {
    mode.contains("nobuild") || mode.contains("zero_build") || mode.ends_with("_zb") || mode.contains("toss")
}

fn ensure_room<'a>(rooms: &'a mut HashMap<String, Room>, mode: &str, host_bots: bool) -> &'a mut Room {
    rooms.entry(mode.to_string()).or_insert_with(|| Room {
        next_id: 1,
        seats: HashMap::new(),
        opened: Instant::now(),
        bots: if host_bots { new_bots(mode) } else { None },
    })
}

fn new_bots(mode: &str) -> Option<HeliosBots> {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x2801)
        | 1;
    #[cfg(test)]
    let mut bots = HeliosBots::new(seed, Box::new(crate::heightmap::FlatGround::parse("0,17408,4600,60000")?));
    #[cfg(not(test))]
    let mut bots = HeliosBots::for_helios(seed).ok()?;
    bots.set_zero_build(zero_build_mode(mode));
    Some(bots)
}

fn route(seats: &mut HashMap<String, Seat>, outcome: Outcome) {
    let (player, shot) = match outcome {
        Outcome::Shot { player, damage } => (player, Some(damage)),
        Outcome::Eliminated { by_player: Some(player), .. } => (player, None),
        Outcome::Eliminated { by_player: None, .. } => return,
    };
    let Some(seat) = seats.values_mut().find(|seat| seat.player == player) else { return };
    match (shot, outcome) {
        (Some(damage), _) => {
            seat.pending_damage += damage.max(0.0);
            seat.pending_shots += 1;
        }
        (None, Outcome::Eliminated { boss, .. }) => {
            seat.pending_kills += 1;
            seat.pending_boss_kills += u32::from(boss);
        }
        _ => {}
    }
}

fn advance(room: &mut Room) {
    let Room { bots: Some(bots), seats, opened, .. } = room else { return };
    let humans: Vec<Player> = seats
        .values()
        .map(|seat| Player {
            id: seat.player,
            pos: (seat.pos[0], seat.pos[1], seat.pos[2]),
            alive: seat.alive,
            targetable: seat.alive && seat.landed,
        })
        .collect();
    for outcome in bots.advance(opened.elapsed().as_secs_f32(), &humans) {
        route(seats, outcome);
    }
}

fn apply_hits(room: &mut Room, account: &str, hits: &[(u32, f32)]) {
    let Room { bots: Some(bots), seats, .. } = room else { return };
    let Some(seat) = seats.get(account).filter(|seat| seat.alive) else { return };
    let (player, from) = (seat.player, seat.pos);
    let mut budget = MAX_DAMAGE_PER_POSE;
    for &(bot, damage) in hits.iter().take(MAX_HITS_PER_POSE) {
        if budget <= 0.0 {
            break;
        }
        if !damage.is_finite() || damage <= 0.0 {
            continue;
        }
        let amount = damage.min(budget);
        budget -= amount;
        if let Some(outcome) = bots.hit(bot, amount, player, from) {
            route(seats, outcome);
        }
    }
}

fn note_landing(room: &mut Room, account: &str) {
    let Room { bots: Some(bots), seats, .. } = room else { return };
    let Some(seat) = seats.get_mut(account) else { return };
    if seat.landed || !seat.alive || !bots.bus_left() {
        return;
    }
    if bots.height_above_ground(seat.pos).is_some_and(|height| height <= LANDED_ABOVE_GROUND) {
        seat.landed = true;
        bots.follow_landing_storm(seat.pos);
        bots.draw_toward(seat.pos, DRAWN_PER_LANDING);
    }
}

fn update_for(room: &mut Room, player: u32) -> Update {
    let others = others_of(room, player);
    let Room { bots: Some(bots), seats, .. } = room else {
        return Update { others, bots: None };
    };
    let seated = seats.len();
    let humans_alive = seats.values().filter(|seat| seat.player != player && seat.alive).count();
    let Some(seat) = seats.values_mut().find(|seat| seat.player == player) else {
        return Update { others, bots: None };
    };
    let feed = BotFeed {
        match_id: bots.match_id.clone(),
        near: bots.near(seat.pos, NEAR_LIMIT),
        others_alive: bots.alive() + humans_alive,
        total: bots.fielded() as usize + seated,
        damage: std::mem::take(&mut seat.pending_damage),
        shots: std::mem::take(&mut seat.pending_shots),
        kills: std::mem::take(&mut seat.pending_kills),
        boss_kills: std::mem::take(&mut seat.pending_boss_kills),
        roster: bots.roster_counts(),
        storm: bots.storm_view(),
    };
    Update { others, bots: Some(feed) }
}

fn others_of(room: &Room, you: u32) -> Vec<Peer> {
    room.seats
        .values()
        .filter(|seat| seat.player != you)
        .map(|seat| Peer {
            id: seat.player,
            name: seat.name.clone(),
            pos: seat.pos,
            yaw: seat.yaw,
        })
        .collect()
}

/// `host_bots` is true only on the public VPS: there the room simulates the match's bots. Local and private hosts leave them to
/// the helper.
pub fn join(account: &str, display: &str, host_bots: bool) -> Result<(u32, [f32; 3], Update), String> {
    join_with_playlist(account, display, host_bots, None)
}

pub fn join_with_playlist(account: &str, display: &str, host_bots: bool, playlist: Option<&str>) -> Result<(u32, [f32; 3], Update), String> {
    if account.is_empty() {
        return Err("missing account".into());
    }
    let mode = mode_key(playlist);
    let mut rooms = room_slot().lock().map_err(|_| "Helios room lock")?;
    rooms.retain(|key, room| {
        expire(room);
        if key != &mode {
            room.seats.remove(account);
        } else if room.seats.len() == 1 && room.seats.get(account).is_some_and(|seat| !seat.alive) {
            room.seats.remove(account);
        }
        !room.seats.is_empty()
    });
    let room = ensure_room(&mut rooms, &mode, host_bots);
    if let Some(seat) = room.seats.get_mut(account) {
        if !seat.alive {
            seat.pos = DEFAULT_SPAWN;
            seat.yaw = 0.0;
            seat.alive = true;
            seat.landed = false;
            seat.pending_damage = 0.0;
            seat.pending_shots = 0;
            seat.pending_kills = 0;
            seat.pending_boss_kills = 0;
        }
        seat.last_seen = Instant::now();
        let player = seat.player;
        let spawn = seat.pos;
        advance(room);
        return Ok((player, spawn, update_for(room, player)));
    }
    if room.seats.len() >= MAX_SEATS {
        return Err("the Helios match is full".into());
    }
    let name = if display.trim().is_empty() {
        account.to_string()
    } else {
        display.chars().filter(|c| !c.is_control()).take(24).collect()
    };
    let player = room.next_id;
    room.next_id = room.next_id.saturating_add(1);
    if !room.seats.is_empty() {
        if let Some(bots) = room.bots.as_mut() {
            bots.retire_for_human();
        }
    }
    room.seats.insert(
        account.to_string(),
        Seat {
            player,
            name,
            pos: DEFAULT_SPAWN,
            yaw: 0.0,
            last_seen: Instant::now(),
            alive: true,
            landed: false,
            pending_damage: 0.0,
            pending_shots: 0,
            pending_kills: 0,
            pending_boss_kills: 0,
        },
    );
    advance(room);
    Ok((player, DEFAULT_SPAWN, update_for(room, player)))
}

/// `hits` are this player's shots on VPS bots since the last pose: (bot id, damage), checked and capped here.
pub fn pose(account: &str, pos: [f32; 3], yaw: f32, alive: bool, hits: &[(u32, f32)]) -> Result<Update, String> {
    if !pos.iter().all(|v| v.is_finite()) || !yaw.is_finite() {
        return Err("not a position".into());
    }
    let mut rooms = room_slot().lock().map_err(|_| "Helios room lock")?;
    let room = rooms.values_mut().find(|room| room.seats.contains_key(account)).ok_or("not in a Helios match")?;
    expire(room);
    let seat = room.seats.get_mut(account).ok_or("not in a Helios match")?;
    seat.last_seen = Instant::now();
    seat.pos = pos;
    seat.yaw = yaw;
    seat.alive = seat.alive && alive;
    let player = seat.player;
    advance(room);
    apply_hits(room, account, hits);
    note_landing(room, account);
    Ok(update_for(room, player))
}

pub fn leave(account: &str) {
    let Ok(mut rooms) = room_slot().lock() else {
        return;
    };
    rooms.retain(|_, room| {
        room.seats.remove(account);
        !room.seats.is_empty()
    });
}

#[cfg(test)]
static TEST_GATE: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub fn lock_for_test() -> std::sync::MutexGuard<'static, ()> {
    TEST_GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
pub fn reset_for_test() {
    if let Ok(mut rooms) = room_slot().lock() {
        rooms.clear();
    }
}

#[cfg(test)]
pub fn age_for_test(seconds: f32) {
    if let Ok(mut rooms) = room_slot().lock() {
        if let Some(room) = rooms.values_mut().next() {
            room.opened = room.opened.checked_sub(std::time::Duration::from_secs_f32(seconds)).unwrap_or(room.opened);
        }
    }
}

#[cfg(test)]
pub fn place_bot_for_test(id: u32, at: [f32; 3]) {
    if let Ok(mut rooms) = room_slot().lock() {
        if let Some(bots) = rooms.values_mut().next().and_then(|room| room.bots.as_mut()) {
            bots.place_for_test(id, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(account: &str, at: [f32; 3]) -> Update {
        pose(account, at, 0.0, true, &[]).expect("pose")
    }

    #[test]
    fn eliminated_shatterpoint_zero_build_player_gets_a_live_seat_on_rejoin() {
        let _gate = lock_for_test();
        reset_for_test();
        let playlist = Some("playlist_retrora_shatterpoint_zb");
        let (first, _, initial) = join_with_playlist("acct-zb", "Zero Builder", true, playlist).unwrap();
        assert_eq!(initial.bots.unwrap().total, 100);
        pose("acct-zb", DEFAULT_SPAWN, 0.0, false, &[]).unwrap();
        assert!(!room_slot().lock().unwrap()["playlist_retrora_shatterpoint_zb"].seats["acct-zb"].alive);

        let (again, spawn, rejoined) = join_with_playlist("acct-zb", "Zero Builder", true, playlist).unwrap();
        assert_eq!(again, first);
        assert_eq!(spawn, DEFAULT_SPAWN);
        assert_eq!(rejoined.bots.unwrap().total, 100);
        let rooms = room_slot().lock().unwrap();
        let room = &rooms["playlist_retrora_shatterpoint_zb"];
        assert!(room.seats["acct-zb"].alive);
        assert!(room.bots.as_ref().unwrap().zero_build());
        drop(rooms);
        reset_for_test();
    }

    #[test]
    fn rejoin_with_another_human_keeps_the_shared_bot_roster() {
        let _gate = lock_for_test();
        reset_for_test();
        let playlist = Some("playlist_retrora_shatterpoint_zb");
        let (first, _, _) = join_with_playlist("acct-a", "Alpha", true, playlist).unwrap();
        let (_, _, joined) = join_with_playlist("acct-b", "Bravo", true, playlist).unwrap();
        let initial_feed = joined.bots.unwrap();
        pose("acct-a", [100.0, 200.0, 300.0], 45.0, false, &[]).unwrap();

        let (again, spawn, rejoined) = join_with_playlist("acct-a", "Alpha", true, playlist).unwrap();
        assert_eq!(again, first);
        assert_eq!(spawn, DEFAULT_SPAWN);
        let feed = rejoined.bots.unwrap();
        assert_eq!(feed.match_id, initial_feed.match_id);
        assert_eq!(feed.total, 100);
        assert_eq!(feed.others_alive, 99);
        reset_for_test();
    }

    #[test]
    fn playlists_keep_rooms_and_zero_build_bot_rules_separate() {
        let _gate = lock_for_test();
        reset_for_test();
        let playlists = [
            ("acct-solo", "Playlist_DefaultSolo", false),
            ("acct-zb", "Playlist_NoBuildBR_Solo", true),
            ("acct-shatter", "playlist_retrora_shatterpoint", false),
            ("acct-shatter-zb", "playlist_retrora_shatterpoint_zb", true),
        ];
        for (account, playlist, _) in playlists {
            let (_, _, update) = join_with_playlist(account, account, true, Some(playlist)).unwrap();
            assert!(update.others.is_empty());
            assert_eq!(update.bots.unwrap().total, 100);
        }
        {
            let rooms = room_slot().lock().unwrap();
            assert_eq!(rooms.len(), 4);
            for (_, playlist, zero_build) in playlists {
                let room = &rooms[&mode_key(Some(playlist))];
                assert_eq!(room.bots.as_ref().unwrap().zero_build(), zero_build);
            }
        }
        let (_, _, switched) = join_with_playlist("acct-solo", "Solo", true, Some("Playlist_NoBuildBR_Solo")).unwrap();
        assert_eq!(switched.others.len(), 1);
        assert_eq!(switched.others[0].name, "acct-zb");
        assert!(!room_slot().lock().unwrap().contains_key("playlist_defaultsolo"));
        for (account, _, _) in playlists {
            leave(account);
        }
        reset_for_test();
    }

    #[test]
    fn two_windows_clients_see_each_other_move() {
        let _gate = lock_for_test();
        reset_for_test();
        let (a, _, joined) = join("acct-a", "Alpha", false).expect("first join");
        assert!(joined.others.is_empty());
        let (b, _, joined) = join("acct-b", "Bravo", false).expect("second join");
        assert_eq!(joined.others.len(), 1);
        assert_eq!(joined.others[0].id, a);
        pose("acct-a", [115_500.0, -9_000.0, 2_250.0], 45.0, true, &[]).expect("alpha pose");
        let seen = pose("acct-b", [115_520.0, -9_010.0, 2_250.0], 90.0, true, &[]).expect("bravo pose").others;
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].id, a);
        assert!((seen[0].pos[0] - 115_500.0).abs() < 1.0);
        assert!((seen[0].yaw - 45.0).abs() < 0.1);
        leave("acct-a");
        let left = pose("acct-b", [115_520.0, -9_010.0, 2_250.0], 90.0, true, &[]).expect("bravo after leave");
        assert!(left.others.is_empty());
        leave("acct-b");
        let _ = b;
        reset_for_test();
    }

    #[test]
    fn overlay_keeps_island_positions_without_a_bus_tick() {
        let _gate = lock_for_test();
        reset_for_test();
        join("acct-a", "Alpha", false).expect("first join");
        join("acct-b", "Bravo", false).expect("second join");
        pose("acct-a", [17_408.0, 4_600.0, 1_900.0], 10.0, true, &[]).expect("alpha island");
        let seen = pose("acct-b", [17_420.0, 4_610.0, 1_900.0], 20.0, true, &[]).expect("bravo island").others;
        assert_eq!(seen.len(), 1);
        assert!((seen[0].pos[0] - 17_408.0).abs() < 0.1);
        assert!((seen[0].pos[1] - 4_600.0).abs() < 0.1);
        let (late, _, joined) = join("acct-c", "Charlie", false).expect("late join");
        assert_eq!(joined.others.len(), 2);
        assert!(late > 0);
        leave("acct-a");
        leave("acct-b");
        leave("acct-c");
        reset_for_test();
    }

    #[test]
    fn local_and_private_hosts_leave_bots_to_the_helper() {
        let _gate = lock_for_test();
        reset_for_test();
        let (_, _, joined) = join("acct-a", "Alpha", false).expect("join");
        assert!(joined.bots.is_none());
        assert!(still("acct-a", [17_408.0, 4_600.0, 90.0]).bots.is_none());
        leave("acct-a");
        reset_for_test();
    }

    #[test]
    fn the_vps_room_hosts_a_shared_mixed_bot_match() {
        let _gate = lock_for_test();
        reset_for_test();
        let (_, _, joined) = join("acct-a", "Alpha", true).expect("first join");
        let feed = joined.bots.expect("the VPS hosts the bots");
        assert_eq!((feed.total, feed.others_alive), (100, 99));
        assert_eq!(feed.roster.iter().sum::<usize>(), 99);
        assert!(feed.near.is_empty(), "bots ride the bus during warmup");
        let (_, _, joined) = join("acct-b", "Bravo", true).expect("second join");
        let feed = joined.bots.expect("one shared bot match");
        assert_eq!((feed.total, feed.others_alive), (100, 98 + 1), "a second player takes a bot's bus seat");
        let first = still("acct-a", DEFAULT_SPAWN).bots.unwrap();
        assert_eq!(first.match_id, feed.match_id);
        assert_eq!(first.others_alive, 99);
        pose("acct-b", DEFAULT_SPAWN, 0.0, false, &[]).expect("bravo is eliminated");
        assert_eq!(still("acct-a", DEFAULT_SPAWN).bots.unwrap().others_alive, 98);
        leave("acct-a");
        leave("acct-b");
        reset_for_test();
    }

    #[test]
    fn vps_bots_shoot_the_landed_player_and_take_their_hits() {
        let _gate = lock_for_test();
        reset_for_test();
        join("acct-a", "Alpha", true).expect("join");
        let ground = [17_408.0, 4_600.0, 90.0];
        for _ in 0..160 {
            age_for_test(1.0);
            still("acct-a", [17_408.0, 4_600.0, 20_000.0]);
        }
        let storm = still("acct-a", ground).bots.unwrap().storm.expect("a storm once the player has landed");
        assert_eq!(storm.center, [ground[0] * 0.4, ground[1] * 0.4]);
        assert_eq!((storm.radius, storm.damage), (110_000.0, 0.0));
        place_bot_for_test(7, [18_408.0, 4_600.0, 0.0]);
        let (mut damage, mut shots, mut seen) = (0.0, 0, false);
        for _ in 0..200 {
            age_for_test(0.1);
            let feed = still("acct-a", ground).bots.unwrap();
            damage += feed.damage;
            shots += feed.shots;
            seen |= feed.near.iter().any(|bot| bot.id == 7);
        }
        assert!(seen, "the bot beside the player is in its feed");
        assert!(shots > 0 && damage >= 0.0, "a VPS bot beside a landed player never shot");
        let mut kills = 0;
        for _ in 0..10 {
            kills += pose("acct-a", ground, 0.0, true, &[(7, 300.0)]).unwrap().bots.unwrap().kills;
            if kills > 0 {
                break;
            }
        }
        assert_eq!(kills, 1, "the VPS credits the player's elimination");
        let feed = pose("acct-a", ground, 0.0, true, &[(7, 300.0), (u32::MAX, f32::NAN)]).unwrap().bots.unwrap();
        assert_eq!(feed.kills, 0, "a dead or unknown bot cannot be killed again");
        assert!(!feed.near.iter().any(|bot| bot.id == 7));
        leave("acct-a");
        reset_for_test();
    }
}
