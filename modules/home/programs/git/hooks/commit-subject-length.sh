limit=64
subject=$(git stripspace --strip-comments <"$1" | sed -n 1p)
case $subject in
"Merge "* | "fixup! "* | "squash! "* | "amend! "* | "Revert \""*) exit 0 ;;
esac
length=$(printf %s "$subject" | LC_ALL=C tr -d '\200-\277' | wc -c)
if [ "$length" -gt "$limit" ]; then
  printf >&2 'warning: commit subject is %d characters, over the %d-character limit\n' "$length" "$limit"
fi
