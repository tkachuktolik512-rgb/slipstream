//! TEST24: independently arbitrate screen and media; native speech is a state,
 //! not a request for Slipstream to perform recognition.
use catplay_carplay::modes::{AirPlayModeState, ChangeModes, ChangeModesResponse,
    EntityEnum, Resource, ResourceConstraint, ResourceController, ResourceID,
    ResourceTransferPriority, ResourceTransferType};

pub(crate) fn screen_allowed(state: &AirPlayModeState) -> bool {
    state.screen.entity() == EntityEnum::Controller
}

/// Initial projection must respect a native overlay already present at connection.
pub(crate) fn initial_screen_candidate(current: &ResourceController) -> Option<ResourceController> {
    if current.screen.entity() == EntityEnum::Controller { return Some(*current); }
    // TEST29R: normal NBT Evo startup reports AccessoryHas + UserInitiated.
    // Restore the proven TEST28 negotiation, but use the existing request_ui
    // constraint checks: never take a borrowed screen, Never, native speech
    // or an active call. A native Take with Never remains authoritative.
    request_ui(current)
}

/// Automatic media can only request a genuinely available resource. Borrowed
/// resources and native calls/speech/navigation must be released first.
pub(crate) fn initial_media_candidate(current: &ResourceController) -> Option<ResourceController> {
    if current.screen.entity() != EntityEnum::Controller ||
        current.phone_call != EntityEnum::None || current.speech.entity != EntityEnum::None ||
        current.turn_by_turn != EntityEnum::None { return None; }
    let mut next = *current;
    if next.main_audio.entity() == EntityEnum::Controller { return Some(next); }
    if next.main_audio.is_borrowed() ||
        !next.main_audio.can_take(ResourceTransferPriority::UserInitiated) { return None; }
    if !next.main_audio.take_by_controller(&Resource::take(ResourceID::MainAudio,
        ResourceTransferPriority::UserInitiated, ResourceConstraint::Anytime, ResourceConstraint::Anytime)) { return None; }
    Some(next)
}

pub(crate) fn media_allowed(state: &AirPlayModeState) -> bool {
    state.main_audio.entity() == EntityEnum::Controller &&
        state.speech.entity == EntityEnum::None && state.phone_call == EntityEnum::None
}

// TEST27: exact BMW nowplaying: foreground intent, in addition to the
// existing absent/empty request. This restores the projection, not a deep
// link into an AA media app; no arbitrary Android URL or intent is opened.
pub(crate) fn foreground_url(url: Option<&str>) -> bool {
    matches!(url,None|Some("")|Some("nowplaying:"))
}

/// Never log URL bodies, query, fragments, userinfo, digits or arbitrary scheme
/// names containing punctuation. Only a short alphabetic ASCII token can be
/// exposed; known schemes may be identified for a nonempty URL without logging
/// any content following the colon.
pub(crate) fn diagnostic_url(url: Option<&str>) -> (Option<&str>,Option<&str>) {
    let Some(value)=url else{return (None,None)};
    let Some((scheme,body))=value.split_once(':') else{return (None,None)};
    let safe=scheme.len()>=2 && scheme.len()<=16 &&
        scheme.bytes().all(|b|b.is_ascii_lowercase());
    if !safe{return (None,None);}
    if body.is_empty(){return (Some(scheme),Some(value));}
    let known=matches!(scheme,"nowplaying"|"nowmusic"|"mobilephone"|"carplay"|"maps"|"http"|"https"|"tel");
    (known.then_some(scheme),None)
}


// Preserve the library's rejection of Borrow by the existing owner.
// A rejected own-screen Borrow can still signal a native overlay attempt;
// block foreground requests until an explicit Unborrow/Untake is accepted.
#[derive(Default)]
pub(crate) struct NativeOverlay { outstanding: bool }
impl NativeOverlay {
    pub fn observe(&mut self, before: &ResourceController, change: &ChangeModes, accepted: bool) {
        for r in &change.resources {
            if r.resource_id != ResourceID::MainScreen {continue;}
            if !accepted && r.transfer_type==ResourceTransferType::Borrow &&
                before.screen.owner()==EntityEnum::Accessory {
                self.outstanding=true;
            }
            if accepted && matches!(r.transfer_type,ResourceTransferType::Unborrow|ResourceTransferType::Untake) {
                self.outstanding=false;
            }
        }
    }
    pub fn blocks_ui(&self)->bool {self.outstanding}
}

// A no-URL RequestUI from the head unit is an explicit foreground request,
// not a timer-based attempt to steal the display. Never override Never,
// a borrowed display (camera etc.), or an active native call/speech.
pub(crate) fn request_ui(current: &ResourceController) -> Option<ResourceController> {
    if current.phone_call != EntityEnum::None || current.speech.entity != EntityEnum::None {
        return None;
    }
    let mut next=*current;
    if next.screen.entity()==EntityEnum::Controller { return Some(next); }
    if next.screen.is_borrowed() || !next.screen.can_take(ResourceTransferPriority::UserInitiated) {
        return None;
    }
    if !next.screen.take_by_controller(&Resource::take(ResourceID::MainScreen,
        ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime,ResourceConstraint::Anytime)) {
        return None;
    }
    Some(next)
}

// Use the existing transactional resource arbitration. An explicit Untake
// releases permanent ownership; CatPlay serializes an unclaimed resource as
// ControllerHas. Align the local state with this wire default on that explicit
// release, rather than automatically taking anything owned by the accessory.
// No claim is made during a Take or Borrow, including reverse-camera use.
pub(crate) fn change(modes: &mut ResourceController, request: &ChangeModes) -> ChangeModesResponse {
    if !modes.process_request(request) { return ChangeModesResponse::error(1); }
    for r in &request.resources {
        if r.transfer_type != ResourceTransferType::Untake { continue; }
        let manager = match r.resource_id {
            ResourceID::MainScreen => &mut modes.screen,
            ResourceID::MainAudio => &mut modes.main_audio,
        };
        if manager.is_unclaimed() {
            let _ = manager.take_by_controller(&Resource::take(r.resource_id,
                ResourceTransferPriority::NiceToHave, ResourceConstraint::Anytime, ResourceConstraint::Anytime));
        }
    }
    ChangeModesResponse::new(modes.serialize_to_state().serialize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use catplay_carplay::modes::{AppState, SpeechMode, ResourceManager, AppStateEnum};
    fn controller() -> ResourceController {
        ResourceController::new(ResourceManager::controller_owned(),ResourceManager::controller_owned())
    }
    fn request(resources: Vec<Resource>, app_states: Vec<AppState>) -> ChangeModes {
        ChangeModes {resources,app_states,reason_str:"TEST24 fixture".into(),initial_permanent_entity:vec![]}
    }
    #[test]
    fn native_speech_is_not_session_failure_or_controller_siri() {
        let mut m=controller();
        let reply=change(&mut m,&request(vec![],vec![AppState::speech(SpeechMode::RecognizingSpeech)]));
        assert!(!reply.is_error());
        let s=m.serialize_to_state();
        assert_eq!(s.speech.entity,EntityEnum::Accessory);
        assert!(screen_allowed(&s));assert!(!media_allowed(&s));
        assert!(!change(&mut m,&request(vec![],vec![AppState::speech(SpeechMode::None)])).is_error());
        assert!(media_allowed(&m.serialize_to_state()));
    }
    #[test]
    fn screen_take_and_release_do_not_change_audio() {
        let mut m=controller();
        assert!(!change(&mut m,&request(vec![Resource::take(ResourceID::MainScreen,
            ResourceTransferPriority::UserInitiated,ResourceConstraint::Never,ResourceConstraint::Never)],vec![])).is_error());
        let s=m.serialize_to_state();assert!(!screen_allowed(&s));assert!(media_allowed(&s));
        assert_eq!(m.screen.entity(),EntityEnum::Accessory);
        assert!(!m.screen.can_take(ResourceTransferPriority::UserInitiated));
        assert!(!change(&mut m,&request(vec![Resource::untake(ResourceID::MainScreen)],vec![])).is_error());
        let s=m.serialize_to_state();assert!(screen_allowed(&s));assert!(media_allowed(&s));
    }
    #[test]
    fn camera_borrow_then_unborrow_respects_constraints() {
        let mut m=controller();
        let r=Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![r],vec![])).is_error());
        assert!(!screen_allowed(&m.serialize_to_state()));assert!(media_allowed(&m.serialize_to_state()));
        assert!(!m.screen.can_take(ResourceTransferPriority::UserInitiated));
        assert!(!change(&mut m,&request(vec![Resource::unborrow(ResourceID::MainScreen)],vec![])).is_error());
        assert!(screen_allowed(&m.serialize_to_state()));
    }
    #[test]
    fn native_call_and_audio_borrow_pause_only_media() {
        let mut m=controller();
        let r=Resource::borrow(ResourceID::MainAudio,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![r],vec![AppState::new(AppStateEnum::PhoneCall,true)])).is_error());
        assert!(screen_allowed(&m.serialize_to_state()));assert!(!media_allowed(&m.serialize_to_state()));
        assert!(!change(&mut m,&request(vec![Resource::unborrow(ResourceID::MainAudio)],vec![
            AppState::new(AppStateEnum::PhoneCall,false)])).is_error());
        assert!(media_allowed(&m.serialize_to_state()));
    }
    #[test]
    fn explicit_request_ui_only_reclaims_permitted_screen() {
        let mut m=controller();
        let take=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::UserInitiated,ResourceConstraint::Anytime);
        assert!(!change(&mut m,&request(vec![take],vec![])).is_error());
        let next=request_ui(&m).expect("permitted user request");
        assert!(screen_allowed(&next.serialize_to_state()));
        assert_eq!(next.main_audio,m.main_audio);
        assert_eq!(m.screen.entity(),EntityEnum::Accessory);
        let never=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Never,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![never],vec![])).is_error());
        assert!(request_ui(&m).is_none());
        let mut m=controller();
        let borrow=Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![borrow],vec![])).is_error());
        assert!(request_ui(&m).is_none());
    }
    #[test]
    fn bmw25_borrow_take_repeat_take_never_returns_screen() {
        let mut m=controller();
        let borrow=Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime);
        assert!(!change(&mut m,&request(vec![borrow],vec![])).is_error());
        assert!(!screen_allowed(&m.serialize_to_state()));
        for _ in 0..3 {
            let take=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::UserInitiated,ResourceConstraint::Anytime);
            assert!(!change(&mut m,&request(vec![take],vec![])).is_error());
            assert!(!screen_allowed(&m.serialize_to_state()));
            assert!(media_allowed(&m.serialize_to_state()));
        }
        // A pending RequestUI candidate doesn't change committed ownership.
        let candidate=request_ui(&m).expect("permitted explicit UI request");
        assert!(screen_allowed(&candidate.serialize_to_state()));
        assert!(!screen_allowed(&m.serialize_to_state()));
        // A new native Take processed against committed state supersedes it.
        let take=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![take],vec![])).is_error());
        assert!(request_ui(&m).is_none());
        assert!(!screen_allowed(&m.serialize_to_state()));
        assert!(!change(&mut m,&request(vec![Resource::untake(ResourceID::MainScreen)],vec![])).is_error());
        assert!(screen_allowed(&m.serialize_to_state()));
        assert!(media_allowed(&m.serialize_to_state()));
    }
    #[test]
    fn bmw26_request_ui_wire_formats(){
        use catplay_carplay::msg::Command;
        // Independent plistlib bplist fixtures, not a round-trip of our own encoder.
        let missing=[98,112,108,105,115,116,48,48,209,1,2,84,116,121,112,101,89,114,101,113,117,101,115,116,85,73,8,11,16,0,0,0,0,0,0,1,1,0,0,0,0,0,0,0,3,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,26];
        let empty=[98,112,108,105,115,116,48,48,210,1,2,3,6,86,112,97,114,97,109,115,84,116,121,112,101,209,4,5,83,117,114,108,80,89,114,101,113,117,101,115,116,85,73,8,13,20,25,28,32,33,0,0,0,0,0,0,1,1,0,0,0,0,0,0,0,7,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,43];
        for (bytes,expected) in [(&missing[..],None),(&empty[..],Some(""))] {
            let Command::RequestUI(ui)=Command::deserialize(bytes).unwrap() else {panic!("wrong command");};
            assert_eq!(ui.url.as_deref(),expected);
            assert!(foreground_url(ui.url.as_deref()));
        }
    }
    #[test]
    fn bmw26_request_ui_empty_only() {
        for url in [None,Some("")] {assert!(foreground_url(url));}
        for url in [" ","carplay:","nowplaying:extra","NowPlaying:","nowplaying:?q=1","nowmusic:","maps:/car/instrumentcluster/map","https://example.invalid","intent:"] {
            assert!(!foreground_url(Some(url)));
        }
    }
    #[test]
    fn bmw26_observed_borrow_take_failed_borrow_unborrow_request_ui(){
        let mut m=controller();let mut overlay=NativeOverlay::default();
        // Real TEST25 16:34:19.418 / 16:34:21.747: NiceToHave + Anytime.
        let borrow=||Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::NiceToHave,ResourceConstraint::Anytime);
        let take=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::UserInitiated,ResourceConstraint::Anytime);
        // 16:34:21.088 repeated Take also succeeded in the raw log.
        for r in [borrow(),take.clone(),take] {
            let req=request(vec![r],vec![]);let before=m;
            let ok=!change(&mut m,&req).is_error();assert!(ok);
            overlay.observe(&before,&req,ok);
            assert!(!screen_allowed(&m.serialize_to_state()));
        }
        let req=request(vec![borrow()],vec![]);let before=m;
        let ok=!change(&mut m,&req).is_error();assert!(!ok);
        overlay.observe(&before,&req,ok);assert!(overlay.blocks_ui());
        assert_eq!(m,before);
        let req=request(vec![Resource::unborrow(ResourceID::MainScreen)],vec![]);
        let before=m;let ok=!change(&mut m,&req).is_error();assert!(ok);
        overlay.observe(&before,&req,ok);assert!(!overlay.blocks_ui());
        assert!(!screen_allowed(&m.serialize_to_state()));
        // The raw log contains only has_url=true. Empty is a documented
        // candidate from another implementation, not a recovered BMW URL.
        assert!(foreground_url(Some("")));
        let candidate=request_ui(&m).expect("permitted foreground candidate");
        assert!(!screen_allowed(&m.serialize_to_state())); // no ACK yet
        assert!(screen_allowed(&candidate.serialize_to_state()));
        assert!(media_allowed(&candidate.serialize_to_state()));
    }
    #[test]
    fn bmw27_nowplaying_wire_and_speech_return_sequence() {
        use catplay_carplay::msg::Command;
        // Independent Python plistlib bplist encoding of the exact URL.
        let bytes=[98,112,108,105,115,116,48,48,210,1,2,3,6,86,112,97,114,97,109,115,84,116,121,112,101,209,4,5,83,117,114,108,91,110,111,119,112,108,97,121,105,110,103,58,89,114,101,113,117,101,115,116,85,73,8,13,20,25,28,32,44,0,0,0,0,0,0,1,1,0,0,0,0,0,0,0,7,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,54];
        let Command::RequestUI(ui)=Command::deserialize(&bytes).unwrap() else {panic!("wrong command");};
        assert_eq!(ui.url.as_deref(),Some("nowplaying:"));
        assert!(foreground_url(ui.url.as_deref()));
        let mut m=controller();
        let mut overlay=NativeOverlay::default();
        // User-supplied TEST26 chronology: Prewarm (no mode change), speech,
        // audio Borrow, screen Take, audio Unborrow, speech None, RequestUI.
        // Transfer constraints are conservative synthetic values because the
        // raw TEST26 archives are not available in this chat.
        let steps=[
            request(vec![],vec![AppState::speech(SpeechMode::RecognizingSpeech)]),
            request(vec![Resource::borrow(ResourceID::MainAudio,ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime)],vec![]),
            request(vec![Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::UserInitiated,ResourceConstraint::Anytime)],vec![]),
            request(vec![Resource::unborrow(ResourceID::MainAudio)],vec![]),
            request(vec![],vec![AppState::speech(SpeechMode::None)]),
        ];
        for (i,req) in steps.iter().enumerate(){
            let before=m;
            let ok=!change(&mut m,req).is_error();assert!(ok);
            overlay.observe(&before,req,ok);
            if i<4 {assert!(!media_allowed(&m.serialize_to_state()));assert!(request_ui(&m).is_none());}
        }
        assert!(media_allowed(&m.serialize_to_state()));
        assert!(!screen_allowed(&m.serialize_to_state()));
        assert!(!overlay.blocks_ui());
        let candidate=request_ui(&m).expect("permitted foreground");
        assert!(!screen_allowed(&m.serialize_to_state())); // until RTSP ACK
        assert!(screen_allowed(&candidate.serialize_to_state()));
        assert_eq!(candidate.main_audio,m.main_audio);
        // Camera borrowing, permanent Never, and phone calls must still block.
        let mut camera=controller();
        assert!(!change(&mut camera,&request(vec![Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never)],vec![])).is_error());
        assert!(request_ui(&camera).is_none());
        assert!(!change(&mut m,&request(vec![Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never,ResourceConstraint::Never)],vec![])).is_error());
        assert!(request_ui(&m).is_none());
        let mut call=controller();
        assert!(!change(&mut call,&request(vec![],vec![AppState::new(AppStateEnum::PhoneCall,true)])).is_error());
        assert!(request_ui(&call).is_none());
    }
    #[test]
    fn bmw29r_observed_normal_startup_accessory_has_user_initiated() {
        // TEST29 15:52:12.082, 15:56:17.922, 16:01:37.503:
        // initial screen and main audio AccessoryHas, UserInitiated / Anytime.
        let mut m=controller();
        let take=|id|Resource::take(id,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::UserInitiated,ResourceConstraint::Anytime);
        assert!(!change(&mut m,&request(vec![take(ResourceID::MainScreen),
            take(ResourceID::MainAudio)],vec![])).is_error());
        assert_eq!(m.screen.entity(),EntityEnum::Accessory);
        assert!(!m.screen.is_unclaimed());
        assert!(m.screen.can_take(ResourceTransferPriority::UserInitiated));
        let next=initial_screen_candidate(&m).expect("normal BMW startup must request permitted MainScreen");
        assert!(screen_allowed(&next.serialize_to_state()));
        assert_eq!(next.main_audio,m.main_audio);
        let audio=initial_media_candidate(&next).expect("restore permitted TEST28 MainAudio priority");
        assert!(media_allowed(&audio.serialize_to_state()));
        // Preserve protected native overlays; no force take.
        let never=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Never,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![never],vec![])).is_error());
        assert!(initial_screen_candidate(&m).is_none());
    }
    #[test]
    fn bmw29_camera_already_active_at_connection_audio_returns_independently() {
        let mut m=controller();
        let camera=Resource::borrow(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Never);
        let audio=Resource::take(ResourceID::MainAudio,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Never,ResourceConstraint::Never);
        assert!(!change(&mut m,&request(vec![camera,audio],vec![])).is_error());
        let before=m;
        assert!(initial_screen_candidate(&m).is_none());
        assert!(initial_media_candidate(&m).is_none());
        assert_eq!(m,before);
        assert!(!change(&mut m,&request(vec![Resource::unborrow(ResourceID::MainScreen)],vec![])).is_error());
        assert!(screen_allowed(&m.serialize_to_state()));
        assert!(!media_allowed(&m.serialize_to_state()));
        assert!(initial_media_candidate(&m).is_none());
        assert!(!change(&mut m,&request(vec![Resource::untake(ResourceID::MainAudio)],vec![])).is_error());
        assert!(media_allowed(&m.serialize_to_state()));
        assert!(initial_media_candidate(&m).is_some());
    }
    #[test]
    fn bmw29_media_borrow_cannot_be_taken_automatically() {
        let mut m=controller();
        assert!(!change(&mut m,&request(vec![Resource::borrow(ResourceID::MainAudio,
            ResourceTransferPriority::NiceToHave,ResourceConstraint::Anytime)],vec![])).is_error());
        assert!(initial_media_candidate(&m).is_none());
        assert!(!change(&mut m,&request(vec![Resource::unborrow(ResourceID::MainAudio)],vec![])).is_error());
        assert!(initial_media_candidate(&m).is_some());
    }
    #[test]
    fn bmw29_request_ui_diagnostics_never_expose_payload_or_execute_phone_url() {
        for u in ["mobilephone:","nowplaying:","unknownscheme:"] {
            let (scheme,exact)=diagnostic_url(Some(u));
            assert_eq!(scheme,u.strip_suffix(':')); assert_eq!(exact,Some(u));
        }
        for u in ["tel:+420123456789","https://example.invalid/path?secret=1","mobilephone:?private=1"] {
            let (_,exact)=diagnostic_url(Some(u));assert!(exact.is_none());
            assert!(!foreground_url(Some(u)));
        }
        for u in ["1234:","user123:","some.private:","veryveryverylongscheme:","untrusted:secret","no-colon"] {
            assert_eq!(diagnostic_url(Some(u)),(None,None));
        }
        assert!(!foreground_url(Some("mobilephone:")));
        assert!(foreground_url(Some("nowplaying:")));
    }
    #[test]
    fn invalid_change_preserves_state() {
        let mut m=controller();let before=m;
        let mut r=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime,ResourceConstraint::Anytime);
        r.transfer_priority=None;
        assert!(change(&mut m,&request(vec![r],vec![AppState::speech(SpeechMode::RecognizingSpeech)])).is_error());
        assert_eq!(m,before);
    }
}
