//! TEST24: independently arbitrate screen and media; native speech is a state,
 //! not a request for Slipstream to perform recognition.
use catplay_carplay::modes::{AirPlayModeState, ChangeModes, ChangeModesResponse,
    EntityEnum, Resource, ResourceConstraint, ResourceController, ResourceID,
    ResourceTransferPriority, ResourceTransferType};

pub(crate) fn screen_allowed(state: &AirPlayModeState) -> bool {
    state.screen.entity() == EntityEnum::Controller
}

pub(crate) fn media_allowed(state: &AirPlayModeState) -> bool {
    state.main_audio.entity() == EntityEnum::Controller &&
        state.speech.entity == EntityEnum::None && state.phone_call == EntityEnum::None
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
    fn invalid_change_preserves_state() {
        let mut m=controller();let before=m;
        let mut r=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime,ResourceConstraint::Anytime);
        r.transfer_priority=None;
        assert!(change(&mut m,&request(vec![r],vec![AppState::speech(SpeechMode::RecognizingSpeech)])).is_error());
        assert_eq!(m,before);
    }
}
