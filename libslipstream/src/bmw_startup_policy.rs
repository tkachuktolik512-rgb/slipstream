//! Initial media readiness depends on recent successful video, not lifetime drops.
//! Keep the proven 2s stability window; no 20/30s legacy trial delays.
use std::time::{Duration,Instant};
const STABLE:Duration=Duration::from_secs(2);
const FRESH:Duration=Duration::from_millis(500);
#[derive(Default)]
pub(crate) struct VideoReadiness {
    first:Option<Instant>,
    last:Option<Instant>,
}
impl VideoReadiness {
    pub fn invalidate(&mut self){self.first=None;self.last=None;}
    pub fn success(&mut self, now:Instant) {
        if self.last.is_none_or(|t|now.saturating_duration_since(t)>FRESH) {
            self.first=Some(now);
        }
        self.last=Some(now);
    }
    pub fn stable(&self,now:Instant)->bool {
        self.first.is_some_and(|t|now.saturating_duration_since(t)>=STABLE) &&
        self.last.is_some_and(|t|now.saturating_duration_since(t)<=FRESH)
    }
}
pub(crate) fn ready(video:bool,alt:bool,tunnel:bool,modes:bool)->bool {
    video && alt && tunnel && modes
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bmw25_backpressure_recovers_and_startup_needs_all_gates(){
        let mut v=VideoReadiness::default();let start=Instant::now();
        for n in 0..21{v.success(start+Duration::from_millis(n*100));}
        assert!(v.stable(start+Duration::from_secs(2)));
        v.invalidate();assert!(!v.stable(start+Duration::from_secs(2)));
        for n in 30..=50{v.success(start+Duration::from_millis(n*100));}
        let now=start+Duration::from_secs(5);
        assert!(v.stable(now));
        for mask in 0..15{assert!(!ready(mask&1!=0,mask&2!=0,mask&4!=0,mask&8!=0));}
        assert!(ready(v.stable(now),true,true,true));
        assert!(!v.stable(now+Duration::from_secs(1)));
    }
}
