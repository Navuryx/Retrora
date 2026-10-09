use crate::bridge::{self, ClientMessage, Match, MOVE_INTERVAL, PROTOCOL};
use crate::world::now;
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connecting,
    Open,
    Closed,
}

impl Phase {
    fn name(self) -> &'static str {
        match self {
            Phase::Connecting => "connecting",
            Phase::Open => "open",
            Phase::Closed => "closed",
        }
    }
}

struct Status {
    phase: Phase,
    reason: Option<String>,
}

pub(crate) struct Link {
    socket: web_sys::WebSocket,
    pub game: Rc<RefCell<Match>>,
    status: Rc<RefCell<Status>>,
    url: String,
    seq: u32,
    last_move: f64,
}

pub(crate) fn seconds() -> f64 {
    now() / 1000.0
}

fn hook<E: JsCast + wasm_bindgen::convert::FromWasmAbi + 'static>(handler: impl FnMut(E) + 'static) -> js_sys::Function {
    Closure::<dyn FnMut(E)>::new(handler).into_js_value().unchecked_into()
}

impl Link {
    pub(crate) fn connect(url: &str, token: &str, name: &str) -> Result<Link, JsValue> {
        if !(url.starts_with("ws://") || url.starts_with("wss://")) {
            return Err(JsValue::from_str("the bridge address must start with ws:// or wss://"));
        }
        let socket = web_sys::WebSocket::new(url)?;
        let game = Rc::new(RefCell::new(Match::default()));
        let status = Rc::new(RefCell::new(Status { phase: Phase::Connecting, reason: None }));

        let join = bridge::encode(&ClientMessage::Join { protocol: PROTOCOL, token: token.to_string(), name: name.to_string(), build: "1.8.1".into() });
        let (s, st) = (socket.clone(), status.clone());
        socket.set_onopen(Some(&hook(move |_: web_sys::Event| {
            st.borrow_mut().phase = Phase::Open;
            let _ = s.send_with_str(&join);
        })));

        let (g, st) = (game.clone(), status.clone());
        socket.set_onmessage(Some(&hook(move |e: web_sys::MessageEvent| {
            let Some(text) = e.data().as_string() else { return };
            match bridge::decode_server(&text) {
                Ok(message) => g.borrow_mut().apply(message, seconds()),
                Err(why) => st.borrow_mut().reason = Some(why),
            }
        })));

        let st = status.clone();
        socket.set_onclose(Some(&hook(move |e: web_sys::CloseEvent| {
            let mut s = st.borrow_mut();
            s.phase = Phase::Closed;
            if s.reason.is_none() {
                s.reason = Some(format!("closed with code {}{}", e.code(), if e.reason().is_empty() { String::new() } else { format!(": {}", e.reason()) }));
            }
        })));

        let st = status.clone();
        socket.set_onerror(Some(&hook(move |_: web_sys::Event| {
            st.borrow_mut().reason.get_or_insert_with(|| "the bridge could not be reached".into());
        })));

        Ok(Link { socket, game, status, url: url.to_string(), seq: 0, last_move: 0.0 })
    }

    pub(crate) fn send_move(&mut self, pos: [f32; 3], yaw: f32, pitch: f32) {
        let t = seconds();
        if self.status.borrow().phase != Phase::Open || t - self.last_move < MOVE_INTERVAL || self.game.borrow().you.is_none() {
            return;
        }
        self.last_move = t;
        self.seq = self.seq.wrapping_add(1);
        let _ = self.socket.send_with_str(&bridge::encode(&ClientMessage::Move { seq: self.seq, pos, yaw, pitch }));
    }

    pub(crate) fn close(&self) {
        let _ = self.socket.send_with_str(&bridge::encode(&ClientMessage::Leave));
        let _ = self.socket.close();
    }

    pub(crate) fn status_json(&self, visible: usize) -> String {
        let g = self.game.borrow();
        let s = self.status.borrow();
        serde_json::json!({
            "url": self.url,
            "state": s.phase.name(),
            "reason": s.reason,
            "you": g.you,
            "match": g.match_id,
            "messages": g.messages,
            "players_left": g.players_left,
            "visible_actors": visible,
            "items": g.items.len(),
            "storm": g.storm,
            "feed": g.feed,
            "ended": g.ended,
            "error": g.error,
        })
        .to_string()
    }
}
