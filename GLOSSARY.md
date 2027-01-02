# Kandong

A personal desktop tool for learning Chinese from text met every day: look up any selected text, screenshot or clipboard content and get readings, word meanings, translation and explanations.

## Apps

**Kandong for Mac**, **Kandong for Windows**:
Two apps with the same purpose and the same words for things, each with its own interface and releases. Just "Kandong" means either.
_Avoid_: Port, Windows version (of the Mac app)

**Core**:
The part of Kandong that is the same whichever app it's in: how a Lookup becomes a Result. It has no interface of its own.
_Avoid_: Engine, backend (a Backend is an AI endpoint)

## Lookups

**Lookup**:
One request by the user to understand a piece of text, producing a Result.
_Avoid_: Query, translation request

**Source**:
Where a Lookup's text came from: a *Selection*, a *Screen capture*, the *Clipboard*, *Other app* (a `kandong://lookup` link), or *History* / *Vocabulary* in the main window.
_Avoid_: Input

**Direction**:
Whether a Lookup is *Learn* (Chinese → English) or *Reverse* (English → Chinese); inferred from the text. Text mixing Chinese and English is Learn first and can be flipped to Reverse.
_Avoid_: Mode, language pair

**Result**:
Everything shown for one Lookup: Reading, Word breakdown, Translation and, on request, Explanation.

**Reading**:
The text with pinyin shown above each character, coloured by tone.
_Avoid_: Ruby, pinyin view

**Passage**:
One block of a long text (a paragraph, or part of a long one), shown as its Reading with its Translation beneath it. Short text has none and is shown whole.
_Avoid_: Chunk, part (what a text is sent to a Backend in), section

**Word breakdown**:
The text split into words, each with its pinyin, gloss and HSK level; a word read two ways (还 hái, 还 huán) appears once per reading.

**Word card**:
What one word picked in the Reading means, with Save and Say; shown at the bottom of the panel.
_Avoid_: Popover, tooltip
_Avoid_: Segmentation, word list

**Add-on dictionary**:
An extra word list the user adds to the built-in dictionary, e.g. technical terms. Its words are read as words, and their meanings show beside the built-in ones.
_Avoid_: Plugin, custom dictionary

**Grammar pattern**:
A construction found in the text by rule, without a Backend, such as 虽然…但是 or 把; shown with what it means and why it is used there. Linux only, so far.
_Avoid_: Grammar point, rule

**Grammar pack**:
The Grammar patterns of some HSK levels, e.g. HSK 3–4. Each can be shown or not; all but the first are downloaded when turned on.
_Avoid_: Grammar level, grammar dictionary

**Translation**:
A natural rendering of the whole text in the other language; a long text's is kept passage by passage.

**Explanation**:
Grammar and usage notes about the text, or about one Passage of a long text, produced only when asked for.
_Avoid_: Analysis, breakdown

**Reused answer**:
An earlier answer (a Translation, its readings or an Explanation) shown again because the same model was asked exactly the same thing.
_Avoid_: Cached result, saved answer (Save is for Vocabulary)

**Regenerate**:
Ask the Backend again and replace the Reused answer.
_Avoid_: Refresh, retry (asking again after a failure)

**Pass-through token**:
A non-Chinese fragment (English word, @mention, hashtag, URL) left untouched: no pinyin, no gloss.

## Steering

**Term**:
A user-defined fixed English rendering of a Chinese expression, used to steer Translation. Not study material.
_Avoid_: Glossary entry, dictionary entry

**Context**:
Free-text description of the user and what they read, sent with every AI request.
_Avoid_: Profile, system prompt

**Backend**:
One AI endpoint the user can choose to answer Lookups, e.g. "Apple Intelligence", "ChatGPT" or "Ollama · qwen3". The user can add several. The *Default backend* answers normally; the *Local backend*, which must run on this computer, answers when the user holds ⇧.
_Avoid_: Provider, model

**Backend type**:
How Kandong connects to AI: *Apple Intelligence* (on this computer; Kandong for Mac only), *ChatGPT* (a connected ChatGPT plan), *Anthropic* (native Claude Messages API), *OpenAI-compatible* (LM Studio, Ollama, OpenRouter with browser sign-in or API key, hosted APIs), *ACP* (a local coding agent spoken to over the Agent Client Protocol, such as Antigravity, Cursor or Grok Build), or one that only translates: *Apple Translate* (Mac only), *Offline Translate* or *Google Translate* (Linux only). Apple Intelligence, Apple Translate, Offline Translate and ChatGPT exist once each; the others are added as needed.

**Thinking**:
How much a model reasons before it answers, set per Backend for translating and for explaining (off, low, … high, or the model's default).
_Avoid_: Reasoning effort (in the UI)

## Learning

**Vocabulary**:
Words the user is learning, each saved with the sentence it was found in.
_Avoid_: Flashcards, saved words, word bank

**Encounter**:
A later Lookup whose text contains a Vocabulary word.

**My level**:
The HSK band at or below which words count as already known.

**Workspace**:
The user-visible folder holding Context, Terms and Vocabulary as plain files.
_Avoid_: Config dir, data folder

## Feedback

**Feedback**:
Anything a user chooses to send about Kandong: a *Suggestion*, a *Problem report* or a *Crash report*. Nothing is sent until the user sends it.
_Avoid_: Ticket, telemetry

**Crash report**:
Feedback about Kandong quitting unexpectedly, offered the next time it opens.
_Avoid_: Crash log (the file the system writes), diagnostics
