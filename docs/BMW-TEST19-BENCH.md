# TEST19 bench implementation

Evidence: earlier user-provided BMW /info excerpt for NBTevo_Y22292I:
100/default input and output 0x0c000000; 101/default output 0x01000000;
102/media output 0x00400000. Reconstructed subset, not raw capture.
The first mask is AAC-ELD mono 16/24k, second AAC-ELD stereo 44.1k,
third AAC-LC stereo 44.1k, per pinned dependency msg/streams.rs.
No explicit stereo media capability for type 100 in these entries.
A previous analysis also reported a successful 102 SETUP on an earlier test;
TEST17B timed out. Treat these as separate sessions; raw traces needed for comparison.

TEST19 extracts the existing exact capability check into a tested function,
does not activate a new audio channel, and keeps TEST18 observation behavior.
Six Rust tests use the actual pinned CatPlay types and constructor. They do
not represent a BMW simulator or independently captured wire responses.
CI runs native regression tests only, without Gradle assembly, signing or APK upload.
No dependency update or upstream code copy. APK release remains blocked on
control-plane evidence, actual test results and review of remaining BMW risks.
