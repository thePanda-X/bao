#!/usr/bin/env bash
# Downloads what corrector-train needs into the given folder: about 250 MB, and 600 MB more for the tagger.
set -euo pipefail
mkdir -p "$1"/{hun,freq,tatoeba,subs,tagger/base,tagger/gv}
cd "$1"
get() { curl -fsSL "$2" -o "$1"; }

dictionaries=https://raw.githubusercontent.com/LibreOffice/dictionaries/master
for part in aff dic; do
  get "hun/es.$part" "$dictionaries/es/es_ES.$part" &
  get "hun/gb.$part" "$dictionaries/en/en_GB.$part" &
  get "hun/us.$part" "$dictionaries/en/en_US.$part" &
done
for language in es en; do
  get "freq/$language.txt" "https://raw.githubusercontent.com/hermitdave/FrequencyWords/master/content/2018/$language/${language}_full.txt" &
  # The first 60 MB is plenty. A cut-off gzip file still unpacks up to the cut.
  curl -fsSL -r 0-60000000 "https://object.pouta.csc.fi/OPUS-OpenSubtitles/v2018/mono/$language.txt.gz" -o "subs/$language.gz" &
done
for language in es en; do
  get "tagger/gv/$language.gz" "https://object.pouta.csc.fi/OPUS-GlobalVoices/v2018q4/mono/$language.txt.gz" &
done
get tagger/base/pytorch_model.bin https://huggingface.co/microsoft/Multilingual-MiniLM-L12-H384/resolve/main/pytorch_model.bin &
# The same subwords as the base model, in a format that is easy to read.
get tagger/base/tokenizer.json https://huggingface.co/FacebookAI/xlm-roberta-base/resolve/main/tokenizer.json &
get freq82k.txt https://raw.githubusercontent.com/wolfgarbe/SymSpell/master/SymSpell/frequency_dictionary_en_82_765.txt &
get tatoeba/es.bz2 https://downloads.tatoeba.org/exports/per_language/spa/spa_sentences.tsv.bz2 &
get tatoeba/en.bz2 https://downloads.tatoeba.org/exports/per_language/eng/eng_sentences.tsv.bz2 &
wait

for language in es en; do
  bzip2 -dc "tatoeba/$language.bz2" | cut -f3 > "tatoeba/$language.txt"
  gzip -dc "tagger/gv/$language.gz" > "tagger/gv/$language.txt"
  gzip -dc "subs/$language.gz" 2>/dev/null > "subs/$language.txt" || true
done
