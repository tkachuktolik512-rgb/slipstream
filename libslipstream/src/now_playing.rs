//! iAP2 Now Playing encoder/subscription model. TEST13B: session-scoped, subscribed playback observations.
//! Field IDs/types cross-checked against iap2-rs receiver's now_playing.rs,
//! types.rs, and iAP2 Wireshark dissector. No synthetic metadata on a real link.
use iap2_proto::ops::control::{ControlMessage,ControlMessageId,Parameter,ParameterId};
use std::collections::BTreeSet;

const MAX_GROUP:usize=2048;
const MAX_STRING:usize=240;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Playback { Stopped=0, Playing=1, Paused=2 }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub title:Option<String>,
    pub artist:Option<String>,
    pub duration_ms:Option<u32>,
    pub position_ms:Option<u32>,
    pub playback:Option<Playback>,
    pub app_name:Option<String>,
}

#[derive(Default)]
pub struct Subscription {
    media:BTreeSet<u16>,
    playback:BTreeSet<u16>,
    last:Option<ControlMessage>,
    active:bool,
}

// Subscription children are empty, length-4 TLVs, not an array of u16 IDs.
fn requested(data:&[u8])->Option<BTreeSet<u16>> {
    if data.len()>MAX_GROUP || data.len()%4!=0 { return None; }
    let mut ids=BTreeSet::new();
    for child in data.chunks_exact(4) {
        if u16::from_be_bytes([child[0],child[1]])!=4 { return None; }
        ids.insert(u16::from_be_bytes([child[2],child[3]]));
    }
    Some(ids)
}

fn bounded_text(text:&str)->String {
    // Strings are null terminated on wire. Avoid embedded NUL or split UTF-8.
    let text=text.split('\0').next().unwrap_or("");
    let mut n=text.len().min(MAX_STRING);
    while !text.is_char_boundary(n) { n-=1; }
    text[..n].to_string()
}

impl Subscription {
    /// Replace the previous subscription atomically. Malformed input disables
    /// output rather than guessing a field layout. Unknown fields are ignored.
    pub fn receive(&mut self, msg:&ControlMessage)->bool {
        match msg.message_id {
            ControlMessageId::StopNowPlayingUpdates => {
                *self=Self::default();
                msg.parameters.is_empty()
            }
            ControlMessageId::StartNowPlayingUpdates => {
                let mut next=Self::default();
                let mut seen=BTreeSet::new();
                for p in &msg.parameters {
                    if !seen.insert(p.id.0) ||
                        usize::from(p.total_length)!=4+p.data.len() {
                        *self=Self::default();
                        return false;
                    }
                    match p.id.0 {
                        0 | 1 => {
                            let Some(ids)=requested(&p.data) else {
                                *self=Self::default(); return false;
                            };
                            if p.id.0==0 { next.media=ids; } else { next.playback=ids; }
                        }
                        _ => {}
                    }
                }
                next.active=true;
                *self=next;
                true
            }
            _=>false,
        }
    }

    /// Build a real 0x5001 from observed values only. A missing Android value is
    /// not interpreted as Playing, Stopped, or a zero playback position.
    /// This does not claim or activate the CarPlay MainAudio resource.
    pub fn update(&mut self, snapshot:&Snapshot)->Option<ControlMessage> {
        if !self.active { return None; }
        let mut media=Vec::new();
        let mut playback=Vec::new();
        if self.media.contains(&1) {
            if let Some(s)=snapshot.title.as_ref() {
                media.push(Parameter::new(ParameterId(1),bounded_text(s)));
            }
        }
        if self.media.contains(&4) {
            if let Some(ms)=snapshot.duration_ms {
                media.push(Parameter::new(ParameterId(4),ms));
            }
        }
        if self.media.contains(&12) {
            if let Some(s)=snapshot.artist.as_ref() {
                media.push(Parameter::new(ParameterId(12),bounded_text(s)));
            }
        }
        if self.playback.contains(&0) {
            if let Some(status)=snapshot.playback {
                playback.push(Parameter::new(ParameterId(0),status as u8));
            }
        }
        if self.playback.contains(&1) {
            if let Some(ms)=snapshot.position_ms {
                playback.push(Parameter::new(ParameterId(1),ms));
            }
        }
        if self.playback.contains(&7) {
            if let Some(s)=snapshot.app_name.as_ref() {
                playback.push(Parameter::new(ParameterId(7),bounded_text(s)));
            }
        }
        let mut groups=Vec::new();
        if !media.is_empty() { groups.push(Parameter::new(ParameterId(0),media)); }
        if !playback.is_empty() { groups.push(Parameter::new(ParameterId(1),playback)); }
        if groups.is_empty() { return None; }
        let msg=ControlMessage::new(ControlMessageId::NowPlayingUpdate,groups);
        if self.last.as_ref()==Some(&msg) { return None; }
        self.last=Some(msg.clone());
        Some(msg)
    }
}

/// Per-session observed playback. Never reuse an earlier vehicle session's
/// metadata. Poller refreshes it even if values have not changed.
#[derive(Clone, Default)]
pub struct Feed(
    std::sync::Arc<std::sync::Mutex<Option<(std::time::Instant, Snapshot)>>>,
    std::sync::Arc<std::sync::atomic::AtomicBool>,
    std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
);

impl Feed {
    pub fn mark_probe_video(&self) {
        if let Ok(mut t) = self.2.lock() { *t = Some(std::time::Instant::now()); }
    }

    pub fn probe_conditions(&self) -> bool {
        self.2.lock().ok().and_then(|t| *t)
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(2))
            && self.recent().is_some_and(|s| s.playback == Some(Playback::Playing))
    }

    pub fn request_probe(&self) -> bool {
        self.probe_conditions() && self.1.compare_exchange(false,true,
            std::sync::atomic::Ordering::AcqRel,std::sync::atomic::Ordering::Acquire).is_ok()
    }

    pub fn probe_requested(&self) -> bool {
        self.1.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn replace(&self, snapshot: Option<Snapshot>) {
        if let Ok(mut value)=self.0.lock() {
            *value=snapshot.map(|s|(std::time::Instant::now(),s));
        }
    }

    pub fn recent(&self)->Option<Snapshot> {
        self.0.lock().ok().and_then(|value| {
            value.as_ref().filter(|(t,_)|t.elapsed()<=std::time::Duration::from_secs(5))
                .map(|(_,s)|s.clone())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use deku::prelude::*;
    fn subscribe(media:&[u16], playback:&[u16])->ControlMessage {
        let group=|id, ids:&[u16]| Parameter::new(ParameterId(id),
            ids.iter().map(|id|Parameter::new(ParameterId(*id),Vec::<u8>::new())).collect::<Vec<_>>());
        ControlMessage::new(ControlMessageId::StartNowPlayingUpdates,
            vec![group(0,media),group(1,playback)])
    }

    #[test]
    fn bmw15_probe_requires_video_playback_and_one_explicit_request() {
        let feed = Feed::default();
        assert!(!feed.request_probe());
        feed.mark_probe_video();
        assert!(!feed.request_probe());
        feed.replace(Some(Snapshot { playback:Some(Playback::Paused), ..Snapshot::default() }));
        assert!(!feed.request_probe());
        feed.replace(Some(Snapshot { playback:Some(Playback::Playing), ..Snapshot::default() }));
        assert!(feed.request_probe());
        assert!(feed.probe_requested());
        assert!(!feed.request_probe());
        feed.replace(None);
        assert!(!feed.probe_conditions());
        assert!(!Feed::default().probe_requested());
    }

    #[test]
    fn bmw_test13_exact_playing_packet() {
        let mut sub=Subscription::default();
        assert!(sub.receive(&subscribe(&[],&[0,1])));
        let msg=sub.update(&Snapshot { playback:Some(Playback::Playing),
            position_ms:Some(1234), ..Snapshot::default() }).unwrap();
        let wire=msg.to_bytes().unwrap();
        assert_eq!(wire,vec![
            0x40,0x40,0,23,0x50,1, // control header
            0,17,0,1, // playback group
            0,5,0,0,1, // Playing
            0,8,0,1,0,0,4,0xd2, // position
        ]);
        let (_,decoded)=ControlMessage::from_bytes((&wire,0)).unwrap();
        assert_eq!(decoded,msg);
        println!("TEST13 exact 0x5001 Play + position packet passed");
    }

    #[test]
    fn bmw_test13_subscription_filter_and_utf8() {
        let mut sub=Subscription::default();
        assert!(sub.receive(&subscribe(&[1,12,65535],&[0])));
        let msg=sub.update(&Snapshot { title:Some("Музика".into()),artist:Some("Artist".into()),
            duration_ms:Some(4000),position_ms:Some(1000),playback:Some(Playback::Paused),
            app_name:Some("App".into()) }).unwrap();
        assert_eq!(msg.parameters.len(),2);
        assert_eq!(msg.parameters[1].data,vec![0,5,0,0,2]);
        let title="Музика".as_bytes();
        let mut expected=vec![0,(5+title.len()) as u8,0,1];
        expected.extend_from_slice(title);
        expected.push(0);
        expected.extend_from_slice(&[0,11,0,12,b'A',b'r',b't',b'i',b's',b't',0]);
        assert_eq!(msg.parameters[0].data,expected);
    }

    #[test]
    fn bmw_test13_play_pause_dedupe_and_stop() {
        let mut sub=Subscription::default();
        let mut s=Snapshot { playback:Some(Playback::Playing), ..Snapshot::default() };
        assert!(sub.update(&s).is_none());
        assert!(sub.receive(&subscribe(&[],&[0])));
        assert!(sub.update(&s).is_some());
        assert!(sub.update(&s).is_none());
        s.playback=Some(Playback::Paused);
        assert_eq!(sub.update(&s).unwrap().parameters[0].data,vec![0,5,0,0,2]);
        s.playback=Some(Playback::Stopped);
        assert_eq!(sub.update(&s).unwrap().parameters[0].data,vec![0,5,0,0,0]);
        assert!(sub.receive(&ControlMessage::new(ControlMessageId::StopNowPlayingUpdates,vec![])));
        assert!(sub.update(&s).is_none());
        assert!(sub.receive(&subscribe(&[],&[0])));
        assert!(sub.update(&s).is_some());
    }

    #[test]
    fn bmw_test13_unknown_metadata_never_fabricated() {
        let mut sub=Subscription::default();
        assert!(sub.receive(&subscribe(&[1,4,12],&[0,1,7])));
        assert!(sub.update(&Snapshot::default()).is_none());
        let msg=sub.update(&Snapshot{position_ms:Some(0),..Snapshot::default()}).unwrap();
        assert_eq!(msg.parameters.len(),1);
        assert_eq!(msg.parameters[0].data,vec![0,8,0,1,0,0,0,0]);
    }

    #[test]
    fn bmw_test13_malformed_and_duplicate_group() {
        let mut sub=Subscription::default();
        let s=Snapshot{playback:Some(Playback::Playing),..Snapshot::default()};
        for data in [vec![0,0,0,0],vec![0,5,0,0,1],vec![0,4,0],vec![0;2052]] {
            assert!(sub.receive(&subscribe(&[],&[0])));
            let msg=ControlMessage::new(ControlMessageId::StartNowPlayingUpdates,
                vec![Parameter::new(ParameterId(1),data)]);
            assert!(!sub.receive(&msg));
            assert!(sub.update(&s).is_none());
        }
        let mut msg=subscribe(&[],&[0]);
        msg.parameters.push(msg.parameters[1].clone());
        assert!(!sub.receive(&msg));
    }

    #[test]
    fn bmw_test13_bounded_strings() {
        assert_eq!(bounded_text("abc\0def"),"abc");
        let s=bounded_text(&"🎵".repeat(200));
        assert_eq!(s.len(),240);
        let s=bounded_text(&format!("x{}","🎵".repeat(200)));
        assert_eq!(s.len(),237);
    }
}
