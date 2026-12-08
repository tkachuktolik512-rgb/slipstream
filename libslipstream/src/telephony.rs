//! TEST28: observed phone state only. Unknown fields are absent, never guessed.
//! R32 tables 95-46 through 95-58. The ordinary Android app cannot identify
//! individual calls without an authorized InCallService.
use iap2_proto::ops::control::{ControlMessage, ControlMessageId, Parameter, ParameterId};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Snapshot {
    pub idle: Option<bool>,
    pub signal: Option<u8>,
    pub registration: Option<u8>,
    pub airplane: Option<bool>,
    pub carrier: Option<String>,
    pub cellular: Option<bool>,
}
#[derive(Clone, Default)]
pub struct Feed(Arc<Mutex<Option<(Instant, Snapshot)>>>);
impl Feed {
    pub fn replace(&self, snapshot: Option<Snapshot>) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = snapshot.map(|s| (Instant::now(), s));
        }
    }
    pub fn recent(&self) -> Option<Snapshot> {
        let slot = self.0.lock().ok()?;
        let (at, s) = slot.as_ref()?;
        (at.elapsed() <= Duration::from_secs(6)).then(|| s.clone())
    }
}
const CALL: &[u16] = &[0,1,2,3,4,6,7,8,9,10,11,12];
const COMM: &[u16] = &[0,1,2,4,5,6,7,8,9,10,11,12,13,14,15,16,17];

type WireFields = Vec<(u16, Vec<u8>)>;
#[derive(Default)]
pub struct Subscription {
    calls: Option<Vec<u16>>,
    communications: Option<Vec<u16>>,
    last_call: Option<WireFields>,
    last_comm: Option<WireFields>,
}
fn requested(message: &ControlMessage, allowed: &[u16]) -> Option<Vec<u16>> {
    let mut ids = Vec::new();
    for p in message.parameters.iter() {
        if !allowed.contains(&p.id.0) || !p.data.is_empty() || ids.contains(&p.id.0) {
            return None;
        }
        ids.push(p.id.0);
    }
    if ids.is_empty() { return None; }
    Some(ids)
}
fn message_if_changed(id: ControlMessageId, params: Vec<Parameter>,
    last: &mut Option<WireFields>) -> Option<ControlMessage> {
    if params.is_empty() { *last = None; return None; }
    let wire = params.iter().map(|p| (p.id.0, p.data.clone())).collect::<WireFields>();
    if last.as_ref() == Some(&wire) { return None; }
    *last = Some(wire);
    Some(ControlMessage::new(id, params))
}
impl Subscription {
    /// Called only on the authenticated tunnel, with the peer's declared receive IDs.
    pub fn receive(&mut self, message: &ControlMessage, accepts_call: bool, accepts_comm: bool) -> bool {
        use ControlMessageId::*;
        match message.message_id {
            StartCallStateUpdates if accepts_call => {
                let Some(ids) = requested(message, CALL) else { return false; };
                if !ids.contains(&2) { return false; }
                self.calls = Some(ids);
                self.last_call = None;
                true
            }
            StartCommunicationsUpdates if accepts_comm => {
                let Some(ids) = requested(message, COMM) else { return false; };
                self.communications = Some(ids);
                self.last_comm = None;
                true
            }
            StopCallStateUpdates if message.parameters.len() == 0 => {
                self.calls = None; self.last_call = None; true
            }
            StopCommunicationsUpdates if message.parameters.len() == 0 => {
                self.communications = None; self.last_comm = None; true
            }
            _ => false,
        }
    }
    pub fn updates(&mut self, snapshot: Option<&Snapshot>) -> Vec<ControlMessage> {
        let Some(s) = snapshot else {
            self.last_call = None;
            self.last_comm = None;
            return Vec::new();
        };
        let mut out = Vec::new();
        if self.calls.is_some() {
            // R32 permits an idle status with no UUID only if no calls are active.
            // A coarse busy state cannot identify, count, or classify a call.
            let params = if s.idle == Some(true) {
                vec![Parameter::new(ParameterId(2), 0u8)]
            } else { Vec::new() };
            if let Some(m) = message_if_changed(ControlMessageId::CallStateUpdate, params, &mut self.last_call) {
                out.push(m);
            }
        }
        if let Some(ids) = &self.communications {
            let mut params = Vec::new();
            for &id in ids {
                let byte = match id {
                    0 if s.cellular == Some(true) => {
                        if s.airplane == Some(true) { Some(0) } else { s.signal.filter(|v| *v <= 5) }
                    }
                    1 if s.cellular == Some(true) => s.registration.filter(|v| *v <= 6),
                    2 => s.airplane.map(u8::from),
                    4 if s.cellular == Some(true) => {
                        if let Some(name) = s.carrier.as_ref().filter(|n| !n.is_empty() && n.len() <= 256 && !n.contains('\0')) {
                            params.push(Parameter::new(ParameterId(id), name.as_str()));
                        }
                        None
                    }
                    5 => s.cellular.map(u8::from),
                    // Slipstream does not implement these capabilities. Do not claim them.
                    7 | 8 | 12..=17 => Some(0),
                    10 if s.idle == Some(true) => Some(0),
                    // TelephonyEnabled, Telecom mute and voicemail require reliable sources.
                    _ => None,
                };
                if let Some(value) = byte {
                    params.push(Parameter::new(ParameterId(id), value));
                }
            }
            if let Some(m) = message_if_changed(ControlMessageId::CommunicationsUpdate, params, &mut self.last_comm) {
                out.push(m);
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use deku::prelude::*;
    fn request(id: ControlMessageId, fields: &[u16]) -> ControlMessage {
        ControlMessage::new(id, fields.iter().map(|&id| Parameter::new(ParameterId(id), &[] as &[u8])).collect())
    }
    #[test]
    fn bmw28_observed_idle_network_wire_and_stop() {
        use ControlMessageId::*;
        let mut sub = Subscription::default();
        let calls = [0,1,2,3,4,6,7,8,9,10,11];
        assert!(!sub.receive(&request(StartCallStateUpdates, &calls), false, true));
        assert!(sub.receive(&request(StartCallStateUpdates, &calls), true, true));
        assert!(sub.receive(&request(StartCommunicationsUpdates, COMM), true, true));
        assert!(sub.updates(None).is_empty());
        let mut s = Snapshot { idle: Some(true), signal: Some(4), registration: Some(5),
            airplane: Some(false), carrier: Some("Test carrier".into()), cellular: Some(true) };
        let updates = sub.updates(Some(&s));
        assert_eq!(updates.len(), 2);
        for m in updates {
            let bytes = m.to_bytes().unwrap();
            let (_, decoded) = ControlMessage::from_bytes((&bytes, 0)).unwrap();
            assert_eq!(decoded.message_id, m.message_id);
            let fields: Vec<_> = decoded.parameters.iter().map(|p| (p.id.0, p.data.clone())).collect();
            if m.message_id == CallStateUpdate {
                assert_eq!(fields, vec![(2, vec![0])]);
            } else {
                assert!(fields.contains(&(0, vec![4])));
                assert!(fields.contains(&(1, vec![5])));
                assert!(fields.contains(&(10, vec![0])));
                assert!(!fields.iter().any(|(id,_)| [6,9,11].contains(id)));
            }
        }
        assert!(sub.updates(Some(&s)).is_empty());
        s.idle = Some(false);
        s.airplane = Some(true);
        let updates = sub.updates(Some(&s));
        assert_eq!(updates.len(),1);
        assert_eq!(updates[0].message_id, CommunicationsUpdate);
        assert!(!updates[0].parameters.iter().any(|p| p.id.0 == 10));
        assert!(updates[0].parameters.iter().any(|p| p.id.0 == 0 && p.data == [0]));
        s.idle = Some(true);
        assert!(sub.updates(Some(&s)).iter().any(|m| m.message_id == CallStateUpdate));
        assert!(sub.receive(&request(StopCallStateUpdates, &[]), true, true));
        assert!(sub.receive(&request(StopCommunicationsUpdates, &[]), true, true));
        assert!(sub.updates(Some(&s)).is_empty());
        assert!(!sub.receive(&request(StartCallStateUpdates, &[2,2]), true, true));
        assert!(!sub.receive(&request(StartCommunicationsUpdates, &[3]), true, true));
    }
}
