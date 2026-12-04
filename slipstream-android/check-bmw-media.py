"""Independent FFmpeg-decoded stereo tone verification (host-only)."""
import array
import math
import sys
import wave
with wave.open(sys.argv[1],"rb") as w:
    assert (w.getframerate(),w.getnchannels(),w.getsampwidth())==(44100,2,2)
    assert 87000 <= w.getnframes() <= 90000
    pcm=array.array("h",w.readframes(w.getnframes()))
if sys.byteorder!="little":
    pcm.byteswap()
# Ignore codec priming; examine 1 second in the steady-state interval.
start=22050*2
left=pcm[start:start+88200:2]
right=pcm[start+1:start+88200:2]
assert len(left)==len(right)==44100
def power(samples,hz):
    a=b=0.0
    for i,x in enumerate(samples):
        t=math.tau*hz*i/44100
        a+=x*math.cos(t)
        b+=x*math.sin(t)
    return (a*a+b*b)/len(samples)**2
for name,samples,wanted,other in (("left",left,440,880),("right",right,880,440)):
    rms=math.sqrt(sum(x*x for x in samples)/len(samples))
    wanted_power=power(samples,wanted)
    other_power=power(samples,other)
    scale=float(sys.argv[2]) if len(sys.argv)>2 else 1.0
    assert 4000*scale<rms<15000*scale,(name,rms)
    assert wanted_power>100*max(other_power,1),(name,wanted_power,other_power)
    print(f"{name}: RMS={rms:.1f}, tone={wanted} Hz, separation={10*math.log10(wanted_power/max(other_power,1)):.1f} dB")
print("TEST12C independent FFmpeg AAC decode and stereo checks passed")
