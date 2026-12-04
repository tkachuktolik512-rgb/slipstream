//! Host-only test of CatPlay's actual resource manager. A locally permitted
//! change is only a candidate, not an acknowledgment from BMW.
use catplay_carplay::modes::{EntityEnum,Resource,ResourceConstraint,
    ResourceController,ResourceID,ResourceManager,ResourceTransferPriority};

pub(crate) fn candidate(current:&ResourceController, proof:bool, mode_ack:bool,
    user_requested:bool, playing:bool)->Option<ResourceController> {
    if !proof || !mode_ack || !user_requested || !playing
        || current.screen.entity()!=EntityEnum::Controller || current.turn_by_turn!=EntityEnum::None
        || current.phone_call!=EntityEnum::None || current.speech.entity!=EntityEnum::None {
        return None;
    }
    let mut next=*current;
    if next.main_audio.entity()!=EntityEnum::Controller {
        if !next.main_audio.can_take(ResourceTransferPriority::UserInitiated) { return None; }
        if !next.main_audio.take_by_controller(&Resource::take(
            ResourceID::MainAudio,ResourceTransferPriority::UserInitiated,
            ResourceConstraint::Anytime,ResourceConstraint::Anytime)) { return None; }
    }
    Some(next)
}

#[test]
fn bmw_test13_resource_candidate_does_not_mutate_actual_state() {
    let current=ResourceController::new(ResourceManager::controller_owned(),
        ResourceManager::accessory_owned(ResourceConstraint::UserInitiated,ResourceConstraint::Never));
    let before=current;
    let next=candidate(&current,true,true,true,true).expect("locally permitted");
    assert_eq!(current,before);
    assert_eq!(current.main_audio.entity(),EntityEnum::Accessory);
    assert_eq!(next.main_audio.entity(),EntityEnum::Controller);
    assert_eq!(next.screen,current.screen);
    assert_eq!(next.phone_call,current.phone_call);
    assert_eq!(next.speech,current.speech);
    assert_eq!(next.turn_by_turn,current.turn_by_turn);
    println!("TEST13 locally permitted candidate, no remote ownership inferred");
}

#[test]
fn bmw_test13_no_forced_audio_take() {
    let current=ResourceController::new(ResourceManager::controller_owned(),
        ResourceManager::accessory_owned(ResourceConstraint::Never,ResourceConstraint::Never));
    assert!(candidate(&current,true,true,true,true).is_none());
    assert_eq!(current.main_audio.entity(),EntityEnum::Accessory);
}

#[test]
fn bmw_test13_audio_requires_all_gates_and_no_call() {
    let mut current=ResourceController::new(ResourceManager::controller_owned(),
        ResourceManager::accessory_owned(ResourceConstraint::Anytime,ResourceConstraint::Anytime));
    for mask in 0..15 {
        assert!(candidate(&current,mask&1!=0,mask&2!=0,mask&4!=0,mask&8!=0).is_none());
    }
    assert!(candidate(&current,true,true,true,true).is_some());
    current.phone_call=EntityEnum::Accessory;
    assert!(candidate(&current,true,true,true,true).is_none());
}
