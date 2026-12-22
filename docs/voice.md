# Speech and Translation

`kastalia-voice` provides blocking operations for `/text-to-speech`, `/translate`,
`/speech-to-text` and `/dictate`.
Run them on a worker thread. The caller selects the text, looks up attachments and
adds the returned audio file or uses the translation. The crate has no UI or graph access.

Before validation, cache lookup or submission, the caches and Google providers normalize
text to Unicode NFC, trim it and replace each run of whitespace with one space. This
includes paragraph breaks. Case matters, so `Sie` and `sie` remain distinct.

## In the App

Add a Google Cloud API key under **Settings > Speech and Translation** (the key stays in the
system keychain). Enable the APIs you use in the key's project. Google recognition
sends audio to Google and requires the Cloud Speech-to-Text API. Text synthesis uses the
Cloud Text-to-Speech API and translation uses the Cloud Translation API. The same page
sets the speaking rate for new clips.

- `/text-to-speech` (also **Graph > Text to Speech…**) speaks the selection, or the block's text
  when nothing is selected. **Add Audio** adds the clip as an audio file block under the block.
  Kastalia then remembers the language and its voice, including an automatically selected voice.
  Cancelling leaves the saved choices alone. Kastalia reuses a clip from the graph or this
  device's cache when its text, language, voice and rate match.
- `/translate` (also **Graph > Translate…**) translates as you type. **From** can detect the
  language, the arrow swaps the languages, and the pair is remembered for each graph on this
  device. **Insert** writes the translation at the caret, or in place of the selection.
- `/speech-to-text` transcribes an audio attachment on the current block or a child. Choose
  the language spoken and click **Transcribe**.
- `/dictate` records from the microphone. **Stop** or the one-minute limit starts transcription.
  Closing the dialog while recording discards the audio. Review or correct the transcript
  before choosing **Insert**. If the block or editor changed, Kastalia copies the text instead.

Both recognition dialogs use a local list of [Speech-to-Text v1 languages](https://docs.cloud.google.com/speech-to-text/docs/v1/speech-to-text-supported-languages)
supported by both recognition models. The last choice is saved as `listen_language` under
`[speech]`, independently of the synthesis language and voice.

## Providers

`Synthesizer` lists voices and reads a `Speech` into an `Audio` file. `GoogleSpeech`
uses [Text-to-Speech v1](https://cloud.google.com/text-to-speech/docs/reference/rest/v1/text/synthesize)
with MP3 output. Supply a voice ID, a BCP-47 language tag and a rate from 0.25 to 2.
The text must contain a non-whitespace character and fit in 5,000 UTF-8 bytes.

`Translator` lists languages and translates a `Passage`. `GoogleTranslate` uses
[Cloud Translation Basic v2](https://cloud.google.com/translate/docs/reference/rest/v2/translate).
Omit `from` for automatic detection. `Translation::detected` holds the result when available.
Plain-text translations preserve literal entities such as `&lt;`. The client enforces
a [100 KB limit](https://docs.cloud.google.com/translate/quotas) locally, counting
100,000 UTF-8 bytes for the entire serialized JSON request, including escaped characters.

Wrap the provider in `Translations` with an entry limit to reuse recent results in memory.
The lookup includes provider ID and revision, source (including automatic detection), target and
normalized text. The least recently used entry goes first.

Google response limits apply while reading, including chunked bodies. The client accepts
up to 16 MiB for synthesis JSON, 1 MiB for voices, languages, recognition or translation, and 64 KiB
for errors. Google errors distinguish an invalid key, a disabled API, permission denial,
invalid requests, quota exhaustion and server failures. Provider messages retain the
explanation with the API key redacted. Transport failures are reported separately.

## Speech to Text

For Google recognition, enable the Cloud Speech-to-Text API in the project that owns the API key.
Audio goes to Google only when you run `/speech-to-text` on an attachment or use `/dictate`
to transcribe microphone input. Playback and local capture send nothing. Dictation records
first and then transcribes because [streaming recognition requires gRPC](https://docs.cloud.google.com/speech-to-text/docs/v1/transcribe-streaming-audio).
Dropping a capture discards it. Neither the recording nor its transcript enters the speech cache.

For an attachment, call `kastalia_media::decode_for_speech(path)`. It accepts the same formats
as the player and stops decoding at 61 seconds so an overlong clip can be rejected locally.
For dictation, call `Microphone::start(Duration::from_secs(60))` on a worker thread. On macOS
this can wait for permission. Read `level()` and `elapsed()` for the meter and timer. The
microphone closes at the deadline even if you call `stop()` later. When `is_finished()`
returns true, call `stop()` on a worker to collect the recording or the device error. Both paths return a
`Pcm` with mono 16 kHz samples. Move its `pcm` and `sample_rate` into a `kastalia_voice::Recording`
with a primary BCP-47 language tag and up to three alternative tags.

`GoogleRecognize` implements `Recognizer`. Its [v1 REST request](https://docs.cloud.google.com/speech-to-text/docs/reference/rest/v1/speech/recognize)
sends base64-encoded little-endian 16-bit PCM, the sample rate, language hints, model and
automatic punctuation setting. The file name and surrounding blocks stay local.
The client enforces [synchronous limits](https://docs.cloud.google.com/speech-to-text/docs/v1/quotas)
of 60 seconds and 10,000,000 bytes for the complete JSON request before sending it.
Choose a shorter clip if either limit is exceeded.

Kastalia uses `latest_short` below 15 seconds and `latest_long` from 15 seconds onward.
The transcript joins the first alternative from each segment. No recognized speech gives
empty text. Language and confidence come from the first nonempty segment when available.
Google warns that [these models' confidence values are unreliable](https://docs.cloud.google.com/speech-to-text/docs/v1/latest-models).

## Local Models

The default desktop build includes multilingual Whisper. Recognition runs on the CPU
in a separate process. Audio and transcripts stay on this device. Only an explicit
download contacts Hugging Face.

| Multilingual model | Total download | Pinned Hugging Face metadata |
| --- | ---: | --- |
| Whisper Base (`base`) | 292,886,385 bytes (279 MiB) | [openai/whisper-base](https://huggingface.co/api/models/openai/whisper-base/tree/e37978b90ca9030d5170a5c07aadb050351a65bb) |
| Whisper Small (`small`) | 969,477,513 bytes (925 MiB) | [openai/whisper-small](https://huggingface.co/api/models/openai/whisper-small/tree/973afd24965f72e36ca33b3055d56a652f456b4d) |

Each directory contains `config.json`, `tokenizer.json` and `model.safetensors`.
The linked trees supply the byte counts and the weights' LFS SHA-256. For the two
Git-tracked JSON files, the catalog uses SHA-256 computed from the pinned bytes
after checking their Git blob IDs against the tree. The crate embeds the 80-bin
[mel filters from Candle](https://github.com/huggingface/candle/blob/59f8e903ca80a32ea7f8514b39748fc979e69e82/candle-examples/examples/whisper/melfilters.bytes)
(64,320 bytes, MIT or Apache-2.0). The previous GGML files cannot be reused.
You can delete `ggml-base.bin` and `ggml-small.bin` from the models cache manually.

`LOCAL_MODELS` lists the models. Each `LocalModel` exposes its pinned `revision`,
a `files` slice of `ModelFile` entries and a combined `bytes()` count.
Pass `cache.join("models")` to `Models::new`. Use `installed` to check all file sizes
and `download` to install with cumulative byte progress and cancellation. Kastalia
verifies each file's length and SHA-256 before atomically switching the `current`
pointer under `<cache>/models/<id>`. A cancelled or failed download leaves the previous
copy in place. Resolve the active directory with `path` after installation. Use
`remove` to reclaim the space.

`WhisperRecognizer::new(&models, "base")` accepts up to ten minutes of mono 16 kHz
signed 16-bit PCM per request. Existing attachment and dictation limits still apply.
Use a primary BCP-47 tag, or `auto` to detect the language from the first speech
window. Whisper ignores alternative hints. It transcribes in the spoken language
using greedy decoding in 30-second windows. `Recognizer::recognize_with_segments`
returns the transcript and segments with start and end times in milliseconds
relative to the recording. Google returns no timings.

One child process per model keeps the weights in memory for three minutes after use.
Each recording starts with fresh decoder state. Kastalia stops a request after two
minutes and starts a new worker on the next request. Long clips can exceed this
deadline on slower CPUs.

### Building with Whisper

Run `mise run build` as usual. The GUI's default `whisper` feature enables
`kastalia-voice/whisper`. Local recognition adds no toolchain requirements.
[Candle](https://docs.rs/crate/candle-transformers/0.11.1/features) uses CPU operations
and Apple's Accelerate framework on macOS. Tokenization uses the Rust regex backend.
No LLVM, libclang or GPU SDK is needed for Whisper. A GUI build with
`--no-default-features` omits both Whisper and media support.

To exercise the ignored transcription test, set `KASTALIA_WHISPER_MODEL` to an
existing model directory containing the three files above, then run

```sh
mise exec -- cargo test --release -p kastalia-voice --features whisper transcribes_fixture_wav -- --ignored
```

The test sends a synthetic English WAV through the worker. Tests never download a model.

## Reusing Audio

Before requesting audio, call `clip_key(&speech, provider, format)` and look for
`key.file_name(format)` among existing attachments. Keep that same name for Anki,
for example `kastalia-<key>.mp3`. Pass the provider by reference. Use a distinct
`Provider::id` for each service or local model and change `revision` when a model or
engine update changes its output. Google providers use an empty revision.

The key is lowercase SHA-256 hex over compact UTF-8 JSON. Version 2 uses the following
field order and eight decimal places for the rate. Format values are `mp3`, `ogg_opus`
and `wav`. Version 1 attachments and cache entries have different keys and will
not be reused automatically.

```json
{"format":"mp3","language":"de-DE","provider":"test","rate":"1.00000000","revision":"","text":"Café Sie","version":2,"voice":"Anna"}
```

### When synthesis is shared

With a shared speech folder such as `<cache>/speech`, cooperating `Speaker` instances
across threads and processes make **at most one synthesis call per key at a time**.
After successful publication, they reuse that clip without calling the provider as
long as it remains present, readable and valid. Different keys can proceed independently.

On a miss, the speaker exclusively locks `<key>.lock`, checks the clip again, and holds
the lock through synthesis and atomic publication. The filesystem must support file
locking and atomic replacement. Leave lock files in place while the cache is in use.
Closing the handle releases the lock, including during panic unwinding. A cache I/O
error during lookup or locking stops the request before synthesis.

The speaker accepts audio up to 16 MiB and reads only regular cache files. It checks
the header before reading the rest. For MP3 it skips any ID3v2 tag and requires two
consecutive complete frames or a single frame ending exactly at EOF. For WAV it checks
the RIFF, format and data chunk sizes. For Ogg Opus it checks the first page and its
identification packet. These structural checks cannot detect every decoding error.
To repair a missing or invalid clip, the speaker writes a temporary file in the same
folder and atomically replaces the destination only after the new audio is ready.

A failed provider call, process interruption before publication, failed write, eviction
or corruption can lead to another paid request. If publication fails, the caller still
receives the generated audio. With disk caching disabled (`None`), only callers sharing
an in-flight operation on the same `Speaker` share its result, including errors. A later
call starts fresh.

## Privacy

All Google providers use the user's API key in the `X-Goog-Api-Key` header over HTTPS.
Synthesis and translation send only the text acted on and the requested language and voice settings.
Google recognition sends the selected audio to Google. Closing the
dialog cannot retract audio already submitted. Listing voices or languages sends no document text.
Cache hits make no provider request.
The device cache holds playable audio under hashed names. Translations stay in memory.
Neither cache stores the API key.

## Fill Missing Audio

**Graph > Fill Missing Audio** (or `/fill-missing-audio`) speaks every card of the shown page whose `anki-note` has
`speak:` text and that has no `kastalia-*.mp3` clip on its block or a child yet. It uses the language and voice Text
to Speech last used and the speaking rate from Settings, at most 200 cards a run. A word already spoken comes from the
device cache instead of Google. Each clip is added under its block as Text to Speech adds it, so Send to Anki uploads
it to the note's Audio field.

All notes on a block share its clip. If they speak different words, give each its own block.
Kastalia skips those blocks, text over 5,000 UTF-8 bytes and blocks that change while audio is
being made. A change to the Typst project or switching graphs also prevents stale clips from
being attached. You can undo all clips added by one run together.
