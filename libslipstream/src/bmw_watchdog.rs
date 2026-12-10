//! TEST29: bounded video-component recovery, never a whole-session reset.
use std::time::{Duration,Instant};
const STALL:Duration=Duration::from_secs(5);
const MAX_REQUESTS:u8=2;
#[derive(Default)]
pub(crate) struct VideoWatchdog {
    since:Option<Instant>,
    requests:u8,
}
impl VideoWatchdog {
    /// Called only on actual encoder frames. A static source or native overlay
    /// is not evidence that the video transport has failed.
    pub fn frame(&mut self, now:Instant, allowed:bool)->bool {
        if !allowed { self.since=None;self.requests=0;return false; }
        let since=*self.since.get_or_insert(now);
        if self.requests>=MAX_REQUESTS || now.saturating_duration_since(since)<STALL {return false;}
        self.since=Some(now);
        self.requests+=1;
        true
    }
    pub fn submitted(&mut self,now:Instant){self.since=Some(now);self.requests=0;}
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bmw29_watchdog_only_recovers_while_visible_and_frames_arrive(){
        let mut w=VideoWatchdog::default();let t=Instant::now();
        for n in 0..40 {assert!(!w.frame(t+Duration::from_secs(n),false));}
        let t=t+Duration::from_secs(40);
        assert!(!w.frame(t,true));
        assert!(w.frame(t+STALL,true));
        assert!(!w.frame(t+STALL+Duration::from_secs(1),true));
        assert!(w.frame(t+STALL*2,true));
        assert!(!w.frame(t+STALL*10,true));
        w.submitted(t+STALL*10);
        assert!(!w.frame(t+STALL*10,true));
        assert!(w.frame(t+STALL*11,true));
        assert!(!w.frame(t+STALL*12,false));
    }
}
