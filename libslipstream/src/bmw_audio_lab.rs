//! Host-only test: non-silent 48k stereo PCM -> TEST11 bridge -> FDK AAC-LC
//! -> CatPlay RTP -> localhost UDP -> RTP depacketize -> optional ADTS export.
//! No car address, no Android build, no connection or resource negotiation.
use crate::media_audio::MediaAudio;
use catplay_carplay::{
    audio::{AudioStreamBasicDescription as Asbd, AudioSink,
        codec::{AudioEncoderFactory, AudioDecoder, AudioDecoderFactory,
            runtime::{AudioEncoderDispatch, AudioDecoderDispatch}}},
    msg::StreamType,
    rtp::{AsRtpPacket,RtpCipher,RTP_PACKET_MAX,record::{RtpRecorder,RtpSink}},
};
use std::{net::{UdpSocket,Ipv4Addr},num::NonZeroUsize,time::Duration};

pub(crate) fn pcm(tick: usize) -> Vec<u8> {
    let mut bytes=Vec::with_capacity(1920);
    for i in tick*480..(tick+1)*480 {
        let t=i as f64/48000.0;
        for hz in [440.0,880.0] {
            let v=(12000.0*(std::f64::consts::TAU*hz*t).sin()) as i16;
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    bytes
}

// ADTS is used only for the independent file decoder. It is not sent as
// part of the CarPlay RTP packet. AAC-LC profile, 44.1kHz, 2 channels.
pub(crate) fn adts(out: &mut Vec<u8>, au: &[u8]) {
    let n=au.len()+7;
    assert!(n<8192 && n>7);
    out.extend_from_slice(&[0xff,0xf1,0x50,0x80|((n>>11) as u8),
        (n>>3) as u8,((n&7)<<5) as u8|0x1f,0xfc]);
    out.extend_from_slice(au);
}

#[test]
fn bmw_test12c_stereo_nonzero_rtp_udp() {
    stereo_capture(crate::media_audio::BufferProfile::Baseline,4,"BMW_TEST12C_AAC_FILE");
}
#[test]
fn bmw26_experimental_buffer_known_pcm_rtp_capture(){
    stereo_capture(crate::media_audio::BufferProfile::Experimental300,20,"BMW_TEST26_AAC_FILE");
}
fn stereo_capture(profile:crate::media_audio::BufferProfile,prefill:usize,export_var:&str){
    let bridge=MediaAudio::with_profile(profile);
    bridge.pending();
    assert!(bridge.accept());
    for i in 0..prefill { assert!(bridge.push_pcm(&pcm(i))); }
    let out=Asbd::fill_aac_lc(44100,2);
    let enc=AudioEncoderDispatch::new(Asbd::fill_pcm(44100,16,16,2,false),out).unwrap();
    let mut dec=AudioDecoderDispatch::new(out).unwrap();
    let frame_samples=NonZeroUsize::new(2048).unwrap();
    assert_eq!(out.frames_per_packet,1024);
    let (mut rec,ring)=RtpRecorder::new(enc,StreamType::MainHighAudio,frame_samples,
        NonZeroUsize::new(2).unwrap(),RtpCipher::None);
    let mut sink=RtpSink::new(ring,frame_samples,||{});
    let receiver=UdpSocket::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let sender=UdpSocket::bind((Ipv4Addr::LOCALHOST,0)).unwrap();
    sender.connect(receiver.local_addr().unwrap()).unwrap();
    let mut rx=RtpCipher::None;
    let mut pending=Vec::new();
    let mut exported=Vec::new();
    let mut count=0u32;
    let mut nonzero=0usize;
    for tick in 0..200 {
        if tick+prefill<200 { assert!(bridge.push_pcm(&pcm(tick+prefill))); }
        pending.extend_from_slice(&bridge.tick());
        while pending.len()>=frame_samples.get() {
            let samples:Vec<_>=pending.drain(..frame_samples.get()).collect();
            sink.write(&samples);
            let mut sent=0;
            rec.drain(|batch| {
                for p in batch {
                    assert_eq!(sender.send(p).unwrap(),p.len());
                    sent+=1;
                }
            }).unwrap();
            assert_eq!(sent,1);
            let mut packet=vec![0u8;RTP_PACKET_MAX];
            let n=receiver.recv(&mut packet).unwrap();
            packet.truncate(n);
            let p=rx.decode(&mut packet).unwrap();
            let h=p.header();
            assert_eq!(h.version,2);
            assert_eq!(h.payload_type,StreamType::MainHighAudio as u8);
            assert_eq!(h.sequence_number,count as u16);
            assert_eq!(h.timestamp,count*1024);
            let mut decoded=vec![0i16;4096];
            let (n,_)=dec.decode(p.payload(),&mut decoded).unwrap();
            assert!(n>0 && n<=decoded.len());
            nonzero+=decoded[..n].iter().filter(|&&s|s!=0).count();
            adts(&mut exported,p.payload());
            count+=1;
        }
    }
    assert_eq!(count,86);
    assert_eq!(pending.len(),(88200-86*1024)*2);
    assert!(nonzero>100_000,"decoder must recover a non-silent signal");
    bridge.disable();
    assert!(!bridge.push_pcm(&pcm(201)));
    assert!(bridge.tick().iter().all(|&s|s==0));
    if let Some(path)=std::env::var_os(export_var) {
        std::fs::write(path,&exported).unwrap();
    }
    println!("TEST12C: {count} RTP packets; {nonzero} nonzero decoded samples; ADTS bytes={}",exported.len());
}
