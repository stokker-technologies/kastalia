# Speech and Translation

`kastalia-voice` provides blocking operations for `/text-to-speech` and `/translate`.
Run them on a worker thread. The caller selects the text, looks up attachments and
adds the returned audio file or uses the translation. The crate has no UI or graph access.

## Providers

`Synthesizer` lists voices and reads a `Speech` into an `Audio` file. `GoogleSpeech`
uses [Text-to-Speech v1](https://cloud.google.com/text-to-speech/docs/reference/rest/v1/text/synthesize)
with MP3 output. Supply a voice ID, a BCP-47 language tag and a rate from 0.25 to 2.
The text must contain a non-whitespace character and fit in 5,000 UTF-8 bytes.

`Translator` lists languages and translates a `Passage`. `GoogleTranslate` uses
[Cloud Translation Basic v2](https://cloud.google.com/translate/docs/reference/rest/v2/translate).
Omit `from` for automatic detection. `Translation::detected` holds the result when available.
Wrap the provider in `Translations` with an entry limit to reuse recent results in memory.
The lookup includes the provider ID, source (including automatic detection), target and
normalized text. The least recently used entry goes first.

## Reusing Audio

Before requesting audio, call `clip_key(&speech, provider.id, format)` and look for
`key.file_name(format)` among existing attachments. Keep that same name for Anki,
for example `kastalia-<key>.mp3`.

The key is lowercase SHA-256 hex over compact UTF-8 JSON. Version 1 uses the following
field order and eight decimal places for the rate. Format values are `mp3`, `ogg_opus`
and `wav`. Both caches normalize text to NFC, trim it and collapse runs of whitespace
to a single space. Case matters, so `Sie` and `sie` remain distinct.

```json
{"format":"mp3","language":"de-DE","provider":"test","rate":"1.00000000","text":"Café Sie","version":1,"voice":"Anna"}
```

Share one `Speaker` across threads so concurrent requests for the same key share
one provider call. Pass the speech folder itself, such as `<cache>/speech`, or `None`
to disable disk caching. The speaker checks the file header, replaces corrupt clips
and publishes `<key>.mp3` by renaming a temporary file in that folder. A failed write
still returns the audio. A later request may then need to synthesize it again.

## Privacy

Both Google providers use the user's API key in the `X-Goog-Api-Key` header over HTTPS.
Only the text acted on leaves the device with the requested language and voice settings.
Listing voices or languages sends no document text. Cache hits make no provider request.
The device cache holds playable audio under hashed names. Translations stay in memory.
Neither cache stores the API key.
