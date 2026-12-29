# Playing Recordings

Play audio in a file block, seek, adjust speed and volume, and keep listening while browsing other
pages. Drag to preview a time and release to seek. Arrow keys on the focused sliders move five
seconds or adjust volume by five percentage points. Click the name in the bottom player to return to
the block. Click a timestamp to play from that point. Kastalia remembers your speed, volume and
listening positions on this device. Turn off Remember Positions in Settings > Appearance > Playback
to clear them. Video opens in your system player.

Linux audio output requires ALSA (`libasound2` or `libasound2t64` on Debian and Ubuntu,
`alsa-lib` on Fedora). Only AAC, M4A and MP4 audio need GStreamer at runtime.
Install `gstreamer1.0-plugins-good` and `gstreamer1.0-libav` on Debian or Ubuntu,
or `gstreamer1-plugins-good` and `gstreamer1-plugin-libav` on Fedora.
WAV PCM, MP3, FLAC, Ogg Vorbis and Ogg Opus work without GStreamer.
