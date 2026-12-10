//! Host parser tests exercise the exact patched CatPlay parser, not a copy.
use catplay_carplay::rtp::{bmw_decode_control,bmw_control_header_hex,BmwControlPacket};
#[test]
fn bmw26_rtcp_range_resend_variants(){
    assert_eq!(bmw_decode_control(&[0x80,0xd5,0,1,0xff,0xff,0,2]),
        Some(BmwControlPacket::AirplayRetransmit{first:65535,count:2}));
    // The documented eight-byte variant uses request sequence 1, nonzero count.
    // A truncated legacy twelve-byte resend must not be reclassified.
    assert!(bmw_decode_control(&[0x80,0xd5,0,2,0,0,0,0]).is_none());
    assert!(bmw_decode_control(&[0x80,0xd5,0,1,0,5,0,0]).is_none());
    assert_eq!(bmw_decode_control(&[0x80,0xd5,0,0,0,0,0,0,0,7,0,3]),
        Some(BmwControlPacket::AirplayRetransmit{first:7,count:3}));
}
#[test]
fn bmw26_rtcp_generic_nack_and_length(){
    let packet=[0x81,205,0,3,0,0,0,1,0,0,0,2,0,17,0,5];
    assert_eq!(bmw_decode_control(&packet),Some(BmwControlPacket::RtcpGenericNack{
        sender_ssrc:1,media_ssrc:2,first_pid:17,first_blp:5,entries:1}));
    assert!(bmw_decode_control(&packet[..15]).is_none());
    let mut invalid=packet;invalid[3]=4;assert!(bmw_decode_control(&invalid).is_none());
}
#[test]
fn bmw26_unknown_16_byte_packet_not_guessed(){
    let data=[0x80,0xd5,0,3,0,0,0,0,0,1,0,2,0xab,0xcd,0xef,0xff];
    // The exact observed family is classified as unknown, never decoded
    // as a retransmission request with invented sequence/count.
    assert_eq!(bmw_decode_control(&data),Some(BmwControlPacket::Unknown{packet_type:0xd5,bytes:16}));
    let mut invalid=data;invalid[3]=4;assert!(bmw_decode_control(&invalid).is_none());
    assert!(bmw_decode_control(&data[..15]).is_none());
    assert_eq!(bmw_control_header_hex(&data),"80d50003");
    assert_eq!(bmw_control_header_hex(&[0x12,0x34,0x56,0x78]),"non-v2");
    for n in 0..4{assert!(bmw_decode_control(&data[..n]).is_none());}
}
#[test]
fn bmw26_receiver_report_and_sync(){
    let mut rr=[0u8;32];rr[0]=0x81;rr[1]=201;rr[3]=7;rr[7]=3;rr[12]=64;rr[19]=12;rr[23]=4;
    assert_eq!(bmw_decode_control(&rr),Some(BmwControlPacket::RtcpReceiverReport{
        ssrc:3,reports:1,first_fraction_lost:Some(64),first_extended_sequence:Some(12),first_jitter:Some(4)}));
    let mut sync=[0u8;20];sync[0]=0x80;sync[1]=0xd4;sync[3]=4;sync[7]=1;sync[19]=2;
    assert_eq!(bmw_decode_control(&sync),Some(BmwControlPacket::AirplaySync{rtp:1,ntp:0,next_rtp:2}));
}
