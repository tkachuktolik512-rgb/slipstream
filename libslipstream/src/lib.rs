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

// TEST 12 has no path into production or Android APKs.
#[cfg(test)]
mod bmw_media_lab;

#[cfg(test)]
mod bmw_rtsp_lab;

#[cfg(test)]
mod media_audio;
#[cfg(test)]
mod bmw_audio_lab;

#[cfg(test)]
mod now_playing;
#[cfg(test)]
mod bmw_resource_lab;

#[cfg(test)]
mod bmw_proxy_lab;
