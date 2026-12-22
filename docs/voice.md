# Speech and Translation

`kastalia-voice` provides blocking operations for `/text-to-speech`, `/translate`,
`/speech-to-text` and `/dictate`.
Run them on a worker thread. The caller selects the text, looks up attachments and
adds the returned audio file or uses the translation. The crate has no UI or graph access.

Before validation, cache lookup or submission, the caches and Google providers normalize
text to Unicode NFC, trim it and replace each run of whitespace with one space. This
includes paragraph breaks. Case matters, so `Sie` and `sie` remain distinct.

## Settings

In **Settings > Speech and Translation**, choose **Translation** independently of
**Speech to Text**. **Google** sends the text to Google. **On This Device** keeps the
text on this device and needs no API key.

Under **Translation Models**, choose **Download** beside German, Russian, Chinese,
Italian, French or Spanish. Kastalia downloads the two directions between English and
that language one at a time. **Cancel** stops the sequence. A completed direction
remains usable, and **Download** resumes with the missing direction. **Remove** deletes
the installed directions, even if only one finished. Speech and translation share one download at a time.

In `settings.toml`, `[speech]` stores `translator = "local"` or `translator = "google"`.
An omitted setting defaults to Google. If Kastalia cannot read the file, it asks you
to choose each provider again. A saved key alone cannot re-enable Google after recovery.
An unavailable local model never switches translation to Google.

Settings writes run in order in the background. A failed save displays a warning
and can leave the previous provider on disk. Before sending text to Google, Translate
asks you to confirm **Use Google** once per launch, and again after a provider change
or failed save. Closing Translate cancels pending submissions from that dialog.

For Google services, add a Google Cloud API key on the same page (the key stays in the
system keychain). Enable the APIs you use in the key's project. Google recognition
sends audio to Google and requires the Cloud Speech-to-Text API. Text synthesis uses the
Cloud Text-to-Speech API and Google translation uses the Cloud Translation API. The same page
sets the speaking rate for new clips.

## In the App

- `/text-to-speech` (also **Graph > Text to Speech…**) speaks the selection, or the block's text
  when nothing is selected. **Add Audio** adds the clip as an audio file block under the block.
  Kastalia then remembers the language and its voice, including an automatically selected voice.
  Cancelling leaves the saved choices alone. Kastalia reuses a clip from the graph or this
  device's cache when its text, language, voice and rate match.
- `/translate` (also **Graph > Translate…**) translates as you type. Google offers **Detect Language**.
  On this device, choose **From** and **To** from the installed directions. Translation between
  two other languages goes through English. The arrow swaps languages when the reverse direction
  is available. Kastalia remembers the pair for each graph on this device. If that pair is
  unavailable locally, the dialog shows the first available pair and keeps your preference
  until you choose a language. **Insert** writes the translation at the caret or replaces the selection.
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
`--no-default-features` omits Whisper, local translation and media support.

To exercise the ignored transcription test, set `KASTALIA_WHISPER_MODEL` to an
existing model directory containing the three files above, then run

```sh
mise exec -- cargo test --release -p kastalia-voice --features whisper transcribes_fixture_wav -- --ignored
```

The test sends a synthetic English WAV through the worker. Tests never download a model.

## Local translation

The default desktop build enables `translate-local` and dispatches the Marian child process.
Local translation runs entirely on the CPU. Only an explicit model download contacts Hugging
Face. Source text, intermediate English and results stay on the device. An unavailable route
returns an error without contacting a cloud service.

Each model covers **one direction**. The table gives the combined size of `config.json`,
`vocab.json`, `source.spm`, `target.spm` and `model.safetensors`.

| Direction | Bytes | Model card license | Pinned Hugging Face API tree |
| --- | ---: | --- | --- |
| English → German | 300,743,569 | [CC BY 4.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-de/blob/0012d6d6ff4b4dd06bee042d3294295f0e587abd/README.md) | [opus-mt-en-de](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-de/tree/0012d6d6ff4b4dd06bee042d3294295f0e587abd) |
| German → English | 300,743,615 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-de-en/blob/6f6b23ef5ef8a586414ad9d2b7dda64ca5352935/README.md) | [opus-mt-de-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-de-en/tree/6f6b23ef5ef8a586414ad9d2b7dda64ca5352935) |
| English → Russian | 311,453,553 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-ru/blob/3ff4dbd98515ba253f08f183e0de0b7ccf189ee3/README.md) | [opus-mt-en-ru](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-ru/tree/3ff4dbd98515ba253f08f183e0de0b7ccf189ee3) |
| Russian → English | 311,453,441 | [CC BY 4.0](https://huggingface.co/Helsinki-NLP/opus-mt-ru-en/blob/7c84e70e05294db4fead6135d04585020413f78b/README.md) | [opus-mt-ru-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-ru-en/tree/7c84e70e05294db4fead6135d04585020413f78b) |
| English → Chinese | 315,292,697 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-zh/blob/8d2be98afc1636a4304936a2c5a013d10e02720e/README.md) | [opus-mt-en-zh](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-zh/tree/8d2be98afc1636a4304936a2c5a013d10e02720e) |
| Chinese → English | 315,292,971 | [CC BY 4.0](https://huggingface.co/Helsinki-NLP/opus-mt-zh-en/blob/badebd2bdd4cdfde141a969df82a0f2c4e3b1dfe/README.md) | [opus-mt-zh-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-zh-en/tree/badebd2bdd4cdfde141a969df82a0f2c4e3b1dfe) |
| English → French | 303,724,630 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-fr/blob/c96fcd7f38a4c0d1ac9b61e255b47f3f7ff55e5e/README.md) | [opus-mt-en-fr](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-fr/tree/c96fcd7f38a4c0d1ac9b61e255b47f3f7ff55e5e) |
| French → English | 303,724,518 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-fr-en/blob/d1e0695bb7088571b5fdc25e950f415ad45c8ff1/README.md) | [opus-mt-fr-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-fr-en/tree/d1e0695bb7088571b5fdc25e950f415ad45c8ff1) |
| English → Spanish | 315,281,541 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-es/blob/fdaddf76f50fcc1583ba42f95965862a7ab30f97/README.md) | [opus-mt-en-es](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-es/tree/fdaddf76f50fcc1583ba42f95965862a7ab30f97) |
| Spanish → English | 315,281,618 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-es-en/blob/725b7965a8cac11ebe80ea671e72e0b7e8b28a9f/README.md) | [opus-mt-es-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-es-en/tree/725b7965a8cac11ebe80ea671e72e0b7e8b28a9f) |
| English → Italian | 346,868,385 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-en-it/blob/5483bd70fe6e934c56875647d5dbad58f09bbd16/README.md) | [opus-mt-en-it](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-en-it/tree/5483bd70fe6e934c56875647d5dbad58f09bbd16) |
| Italian → English | 347,592,596 | [Apache 2.0](https://huggingface.co/Helsinki-NLP/opus-mt-it-en/blob/d43c8316fd1645309b94b88ec52b13e505cc91d9/README.md) | [opus-mt-it-en](https://huggingface.co/api/models/Helsinki-NLP/opus-mt-it-en/tree/d43c8316fd1645309b94b88ec52b13e505cc91d9) |

**Attribution.** The [Helsinki-NLP research group](https://huggingface.co/Helsinki-NLP)
at the University of Helsinki created the OPUS-MT models. The
[OPUS-MT project](https://github.com/Helsinki-NLP/OPUS-MT-train) identifies its pretrained
models as [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Some Hugging Face
model cards specify [Apache 2.0](https://www.apache.org/licenses/LICENSE-2.0) instead,
as recorded above. The weights are safetensors conversions by Hugging Face's SFconvertbot
in the Helsinki-NLP repositories. Kastalia downloads the pinned files unchanged and
ships no model weights.

As in [Candle’s Marian example](https://github.com/huggingface/candle/tree/main/candle-examples/examples/marian-mt),
the catalog uses conversion commits with a shared embedding named `model.shared.weight`.
The API trees supply file lengths and the weights’ LFS SHA-256. For the four Git blobs
per model, the catalog uses SHA-256 calculated from the pinned bytes after verifying each
Git blob ID. Installation uses the same verification, cancellation and atomic replacement
as Whisper.

Use `kastalia_voice::TRANSLATION_PAIRS` to find a `TranslationPair` by `from` and `to`.
Pass `pair.model.id` to `Models::download`, `installed`, `path` or `remove`.
`LocalTranslator::new(&models)` implements `Translator`. Its `languages()` lists both
endpoints of installed directions with English display names. Use `can_translate(from, to)`
to check a direction. Set `Passage::from` explicitly. Local detection is unavailable.
A direct model takes priority. German to Russian, for example, needs both `opus-mt-de-en`
and `opus-mt-en-ru`. Pivoting takes two inference steps and can introduce additional
errors. The translation cache key includes the provider’s pinned model revisions.

Each step accepts up to 5,000 Unicode characters after normalization. The worker splits
sentences into windows of at most half the model context to allow for expansion.
Greedy decoding excludes padding and language selectors and looks up output pieces
in the shared `vocab.json`. If the decoder repeats a phrase in a loop or runs out of
space, the worker bisects that window and retries up to three levels deep.
Chinese output uses the [Simplified Mandarin target token](https://huggingface.co/Helsinki-NLP/opus-mt-en-zh).
Each direction uses a separate worker with a two-minute deadline per step and a three-minute
idle lifetime. A timeout discards the worker. Long texts can exceed the deadline on slower CPUs.

Enable `kastalia-voice/translate-local` independently of Whisper. Candle, Rust tokenizers
and the Rust protobuf reader require no additional C or C++ toolchain. Executables must
dispatch `kastalia_voice::marian::WORKER_FLAG` to `kastalia_voice::marian::serve()` before
logging or UI startup. To run the ignored live test, set `KASTALIA_MARIAN_MODEL` to an
existing English-to-German directory containing the five files above and run

```sh
mise exec -- cargo test -p kastalia-voice --features translate-local --lib translates_german -- --ignored
```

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
Google synthesis and translation send only the text acted on and the requested language and voice settings.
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
