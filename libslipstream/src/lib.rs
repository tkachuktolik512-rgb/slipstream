pub mod access_unit;
pub mod airplay;
pub mod bluetooth;
pub mod carplay_ctrl;
pub mod carplay_init;
pub mod carplay_peripheral;
pub mod hid;
pub mod iap2_tunnel;
pub mod sdp;
pub mod usb_schema;
pub mod uuid;

pub mod now_playing;
pub mod telephony;

pub mod media_audio;
pub mod bmw_media_output;
#[cfg(test)]
mod bmw_audio_lab;
#[cfg(test)]
mod bmw_resource_lab;
#[cfg(test)]
mod bmw_proxy_lab;

mod bmw_audio_policy;

mod bmw_resource_policy;

mod bmw_startup_policy;

#[cfg(test)]
mod bmw_rtcp_lab;

mod bmw_watchdog;
