use crate::bridge::{self, ClientMessage, ServerMessage, PROTOCOL};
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

/// The match socket. What the server says waits in `inbox` for the page's frame to take.
pub(crate) struct Link {
    socket: web_sys::WebSocket,
    inbox: Rc<RefCell<Vec<ServerMessage>>>,
    status: Rc<RefCell<Status>>,
    url: String,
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
            return Err(JsValue::from_str("the match address must start with ws:// or wss://"));
        }
        let socket = web_sys::WebSocket::new(url)?;
        let inbox = Rc::new(RefCell::new(Vec::new()));
        let status = Rc::new(RefCell::new(Status { phase: Phase::Connecting, reason: None }));

        let join = bridge::encode(&ClientMessage::Join { protocol: PROTOCOL, token: token.to_string(), name: name.to_string(), build: "1.8.1".into() });
        let (s, st) = (socket.clone(), status.clone());
        socket.set_onopen(Some(&hook(move |_: web_sys::Event| {
            st.borrow_mut().phase = Phase::Open;
            let _ = s.send_with_str(&join);
        })));

        let (q, st) = (inbox.clone(), status.clone());
        socket.set_onmessage(Some(&hook(move |e: web_sys::MessageEvent| {
            let Some(text) = e.data().as_string() else { return };
            match bridge::decode_server(&text) {
                Ok(ServerMessage::Error { reason }) => {
                    st.borrow_mut().reason = Some(reason.clone());
                    q.borrow_mut().push(ServerMessage::Error { reason });
                }
                Ok(message) => q.borrow_mut().push(message),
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
            st.borrow_mut().reason.get_or_insert_with(|| "the match server could not be reached".into());
        })));

        Ok(Link { socket, inbox, status, url: url.to_string() })
    }

    pub(crate) fn take(&self) -> Vec<ServerMessage> {
        std::mem::take(&mut self.inbox.borrow_mut())
    }

    pub(crate) fn send(&self, message: &ClientMessage) {
        if self.status.borrow().phase == Phase::Open {
            let _ = self.socket.send_with_str(&bridge::encode(message));
        }
    }

    pub(crate) fn close(&self) {
        self.send(&ClientMessage::Leave);
        let _ = self.socket.close();
    }

    pub(crate) fn status(&self) -> (&'static str, Option<String>) {
        let s = self.status.borrow();
        (s.phase.name(), s.reason.clone())
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }
}
