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
    fn invalid_change_preserves_state() {
        let mut m=controller();let before=m;
        let mut r=Resource::take(ResourceID::MainScreen,ResourceTransferPriority::UserInitiated,ResourceConstraint::Anytime,ResourceConstraint::Anytime);
        r.transfer_priority=None;
        assert!(change(&mut m,&request(vec![r],vec![AppState::speech(SpeechMode::RecognizingSpeech)])).is_error());
        assert_eq!(m,before);
    }
}
