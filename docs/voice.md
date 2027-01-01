# Speech and Translation

Kastalia speaks a block's text, writes down what you say or what a recording holds, and translates.
Speech recognition and translation can run on your device or through Google; speech is made by Google
with your own API key.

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
asks you to confirm **Use Google** after a failed save or a provider change. Closing Translate cancels pending submissions from that dialog.

For Google services, add a Google Cloud API key on the same page (the key stays in the
system keychain). Enable the APIs you use in the key's project. Google recognition
sends audio to Google and requires the Cloud Speech-to-Text API. Text synthesis uses the
Cloud Text-to-Speech API and Google translation uses the Cloud Translation API. The same page
sets the speaking rate for new clips.

## Fill Missing Audio

**Graph > Fill Missing Audio** (or `/fill-missing-audio`) speaks every block of the shown page that says what to speak
and has no `kastalia-*.mp3` clip on its block or a child yet. A block says it with an [Anki card](anki.md) that has
`speak:`, or with any function that calls `spoken` from [`/kastalia.typ`](typst.md#built-in-helpers). It uses the
language and voice Text to Speech last used and the speaking rate from Settings, at most 200 blocks a run. A word
already spoken comes from the device cache instead of Google. Each clip is added under its block as Text to Speech adds
it, so Send to Anki uploads it to the note's Audio field.

Everything a block says shares its clip. If that is several texts, give each its own block.
Kastalia skips those blocks, text over 5,000 UTF-8 bytes and blocks that change while audio is
being made. A change to the Typst project or switching graphs also prevents stale clips from
being attached. You can undo all clips added by one run together.

## Privacy

- With **On This Device**, audio, text and results stay on the device. Only a model download, which you
  start yourself, contacts Hugging Face.
- With **Google**, translation and speech send only the text you act on and the language and voice
  settings, and recognition sends the selected audio. Closing the dialog cannot take back what was
  already sent.
- The API key stays in the system keychain.
- Clips are kept in a cache on this device under hashed names, so speaking the same text again sends
  nothing. Translations are kept in memory only.

[Speech and translation engines](voice-engines.md) describes the providers, the local models with their
sizes and licenses, and the clip cache.
