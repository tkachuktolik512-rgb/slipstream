//! TEST19: explicit receiver capabilities, not a proof of receiver interoperability.
//! Keep the TEST18 live diagnostic disabled for new audio SETUPs.
use catplay_carplay::msg::{AudioFormat, AudioFormatStruct, AudioType, StreamType};

/// Require an explicit matching role, stream and complete output format.
fn supports_output(
    formats: &[AudioFormatStruct],
    stream: StreamType,
    role: AudioType,
    format: AudioFormat,
) -> bool {
    formats.iter().any(|entry| {
        entry.stream_type == stream
            && entry.audio_type.as_ref() == Some(&role)
            && entry.audio_output_formats.as_ref().is_some_and(|f| f.contains(format.clone()))
    })
}

/// Same deliberately narrow production eligibility as TEST18. No fallback to 100.
pub(crate) fn legacy_media_supported(formats: &[AudioFormatStruct]) -> bool {
    supports_output(formats, StreamType::MainHighAudio, AudioType::Media,
        AudioFormat::AAC_LC_44100_STEREO)
}

#[cfg(test)]
mod tests {
    use super::*;
    use catplay_carplay::msg::StreamDescriptionAudio;
    use std::time::Duration;

    fn entry(stream_type: StreamType, audio_type: Option<AudioType>, output: Option<u64>,
        input: Option<u64>) -> AudioFormatStruct {
        AudioFormatStruct {
            stream_type, audio_type,
            audio_output_formats: output.map(AudioFormat::from_bits_retain),
            audio_input_formats: input.map(AudioFormat::from_bits_retain),
        }
    }

    // Reconstructed from the user's previously supplied /info log for NBTevo_Y22292I.
    // These are the observed entries, not a full capability response or raw packet capture.
    fn bmw_profile() -> Vec<AudioFormatStruct> {
        vec![
            entry(StreamType::MainAudio, Some(AudioType::Default), Some(0x0c000000), Some(0x0c000000)),
            entry(StreamType::AltAudio, Some(AudioType::Default), Some(0x01000000), None),
            entry(StreamType::MainHighAudio, Some(AudioType::Media), Some(0x00400000), None),
        ]
    }

    #[test]
    fn bmw19_observed_wire_masks() {
        assert_eq!(AudioFormat::AAC_LC_44100_STEREO.bits(), 0x00400000);
        assert_eq!(AudioFormat::AAC_ELD_44100_STEREO.bits(), 0x01000000);
        assert_eq!((AudioFormat::AAC_ELD_16000_MONO | AudioFormat::AAC_ELD_24000_MONO).bits(), 0x0c000000);
    }

    #[test]
    fn bmw19_observed_media_format() {
        let f = bmw_profile();
        assert!(legacy_media_supported(&f));
        assert!(!supports_output(&f, StreamType::MainHighAudio, AudioType::Media,
            AudioFormat::AAC_LC_48000_STEREO));
        assert!(!supports_output(&f, StreamType::MainAudio, AudioType::Media,
            AudioFormat::PCM_48000_STEREO));
        assert!(!supports_output(&f, StreamType::MainAudio, AudioType::Media,
            AudioFormat::AAC_LC_44100_STEREO));
    }

    #[test]
    fn bmw19_keep_alt_separate() {
        let f = bmw_profile();
        assert!(supports_output(&f, StreamType::AltAudio, AudioType::Default,
            AudioFormat::AAC_ELD_44100_STEREO));
        assert!(!supports_output(&f, StreamType::AltAudio, AudioType::Media,
            AudioFormat::AAC_LC_44100_STEREO));
        assert!(legacy_media_supported(&f));
    }

    #[test]
    fn bmw19_wrong_role_or_stream_rejected() {
        for f in [
            vec![entry(StreamType::MainAudio, Some(AudioType::Media), Some(0x00400000), None)],
            vec![entry(StreamType::MainHighAudio, Some(AudioType::Default), Some(0x00400000), None)],
            vec![entry(StreamType::MainHighAudio, None, Some(0x00400000), None)],
            vec![entry(StreamType::MainHighAudio, Some(AudioType::Media), None, Some(0x00400000))],
            vec![],
        ] {
            assert!(!legacy_media_supported(&f));
        }
    }

    #[test]
    fn bmw19_wired_pcm_is_not_implicit_wireless_fallback() {
        // Synthetic contrast, based on the CatPlay MHI2 PCM proxy architecture.
        let f = vec![entry(StreamType::MainAudio, Some(AudioType::Media), Some(0x8000), None)];
        assert!(supports_output(&f, StreamType::MainAudio, AudioType::Media,
            AudioFormat::PCM_48000_STEREO));
        assert!(!legacy_media_supported(&f));
    }

    #[test]
    fn bmw19_setup_descriptor_matches_advertised_media() {
        // Constructor-level test with the real pinned library, not a wire trace.
        let d = StreamDescriptionAudio::new(
            1, Duration::from_millis(100), StreamType::MainHighAudio,
            AudioFormat::AAC_LC_44100_STEREO, AudioType::Media,
            None, None, false, false, true,
        );
        assert_eq!(d.stream_type as u8, 102);
        assert_eq!(d.audio_format.bits(), 0x00400000);
        assert_eq!(d.audio_latency_ms, 100);
        assert!(!d.input);
        assert!(supports_output(&bmw_profile(), StreamType::MainHighAudio,
            AudioType::Media, d.audio_format));
    }
}
