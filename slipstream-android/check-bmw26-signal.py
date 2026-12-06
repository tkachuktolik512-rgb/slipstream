"""Host-only known sine comparison: phase-aligned residual and short-window levels.
Not a perceptual audio quality score and not a BMW playback measurement.
"""
import array, math, sys, wave
with wave.open(sys.argv[1],"rb") as w:
    assert (w.getframerate(),w.getnchannels(),w.getsampwidth())==(44100,2,2)
    pcm=array.array("h",w.readframes(w.getnframes()))
if sys.byteorder!="little":
    pcm.byteswap()
# AAC group delay is deliberately excluded. Fit sine and cosine to the
# known frequencies over one second, so constant codec phase is immaterial.
for channel,hz in enumerate((440,880)):
    x=pcm[22050*2+channel:66150*2+channel:2]
    assert len(x)==44100
    a=[math.cos(math.tau*hz*i/44100) for i in range(len(x))]
    b=[math.sin(math.tau*hz*i/44100) for i in range(len(x))]
    ca=2*sum(v*c for v,c in zip(x,a))/len(x)
    cb=2*sum(v*s for v,s in zip(x,b))/len(x)
    expected=[ca*c+cb*s for c,s in zip(a,b)]
    power=sum(v*v for v in x)
    residual=math.sqrt(sum((v-e)**2 for v,e in zip(x,expected))/max(power,1))
    window_ratios=[]
    for i in range(0,len(x),882):
        window_ratios.append(math.sqrt(sum(v*v for v in x[i:i+882])/max(sum(e*e for e in expected[i:i+882]),1)))
    assert residual<0.25,(channel,"phase-aligned residual",residual)
    assert min(window_ratios)>0.65,(channel,"short-window dropout",min(window_ratios))
    print(f"TEST26 channel={channel} hz={hz} relative_residual={residual:.5f} min_20ms_level_ratio={min(window_ratios):.5f}")
print("TEST26 known PCM/AAC signal checks passed")
