#!/bin/sh
# Stands in for the agent CLI in tests: a made-up explanation, or a failure asked for in the notes.
test -f "$HONDANA_IMAGE" || exit 2
case "$HONDANA_PROMPT" in
  *SLEEP*) sleep 30 ;;
  *FAIL*) echo "made-up failure" >&2; exit 1 ;;
  *GARBAGE*) echo "not json"; exit 0 ;;
  *"Manga title: READER"*)
    cat <<'JSON'
{"summary":"Someone remembers a book.",
 "bubbles":[{"text":"懐かしい本だ。","reading":"なつかしいほんだ。","speaker":"a child","kind":"speech",
   "meaning":"That book takes me back.","grammar":[{"pattern":"だ","note":"states it <script>x</script>"}],
   "words":[{"word":"本","reading":"ほん","meaning":"this volume","surface":"本"}]}]}
JSON
    exit 0 ;;
esac
cat <<'JSON'
{"type":"result","is_error":false,"structured_output":{
  "summary":"A cat sleeps.",
  "bubbles":[{"text":"猫が寝ている","reading":"ねこがねている","speaker":"narrator","kind":"narration",
    "meaning":"The cat is sleeping. <script>alert(1)</script>",
    "grammar":[{"pattern":"ている","note":"ongoing action"}],
    "words":[{"word":"猫","reading":"ねこ","meaning":"cat <script>x</script>","surface":"猫"},
             {"word":"寝る","reading":"ねる","meaning":"to sleep","surface":"寝て"},
             {"word":"いる","reading":"いる","meaning":"to be","surface":"いる"},
             {"word":"<b>犬</b>","reading":"いぬ","meaning":"dog","surface":"犬"}]}]}}
JSON
