# Diarization evaluation recordings

The native diarization CI smoke test uses two publicly shared, naturally recorded multi-speaker samples:

- **Kiswahili:** A_023_230.mp3 from [Liva AI Swahili-ASR](https://huggingface.co/datasets/liva-ai/swahili-asr), licensed CC BY 4.0. The dataset card describes human-reviewed conversational transcripts and speaker turns. Attribution: Liva AI, *Swahili-ASR: 1400-Hour Conversational Speech Corpus*.
- **English:** en_000001.ogg from [DataHive English Conversations Sample](https://huggingface.co/datasets/datahiveai/en-us-conversations-sample), licensed CC BY 4.0. The dataset card describes naturally recorded two-speaker conversations and participant consent. Attribution: DataHive AI, *English Conversations Sample*.

These files are downloaded only into the GitHub Actions temporary workspace; they are not included in the RustKlap release ZIP or committed to this repository. The test checks that the native diarizer emits valid timestamps and at least two anonymous speaker labels. It does not attempt to identify real people.

The recordings are test fixtures, not a substitute for a broader benchmark. A production acceptance review should still include diverse microphones, accents, overlap, room noise, and longer conversations.
