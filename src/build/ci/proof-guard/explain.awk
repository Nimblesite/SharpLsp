# Checks lines found in the repository (`path:line:text` on stdin) against a list of explained ones. Prints each failure.
#   -v allow=FILE   lines `path | phrase | reason`. The path is one file, never a pattern. The phrase is at least 12 characters
#                   long and on exactly one such line; it explains its own words there and nothing else. Or it is `N lines`, for
#                   a document whose subject is proofs: then the file holds exactly N such lines, so the next one added has to
#                   be read.
#   -v claims=ERE   what makes a line need an explanation, looked for again in the words no phrase explains. May be left out.
#   -v tied=FILE    proof files; a line that names one of them needs no explanation. May be left out.
#   -v fault=TEXT   what is wrong with a line that nothing explains.
function trimmed(s) { gsub(/^[ \t]+|[ \t]+$/, "", s); return s }
function wrong(s) { print list ": " s }
BEGIN {
  list = allow; sub(/.*\//, "", list)
  if (tied != "") while ((getline line < tied) > 0) { n = split(line, parts, "/"); proof[parts[n]] = 1 }
  while ((getline line < allow) > 0) {
    if (line ~ /^[ \t]*(#|$)/) continue
    count++; split(line, field, "|"); raw[count] = line
    path[count] = trimmed(field[1]); phrase[count] = trimmed(field[2]); whole[count] = phrase[count] ~ /^[0-9]+ lines$/
    if (path[count] ~ /[*?]/) { wrong("a pattern would explain lines nobody has read, so name one file: " line); path[count] = "" }
    if (!whole[count] && length(phrase[count]) < 12) { wrong("the phrase must be at least 12 characters of the line it explains: " line); path[count] = "" }
    if (trimmed(field[3]) == "") wrong("this line gives no reason: " line)
  }
}
{
  file = $0; sub(/:.*/, "", file); rest = substr($0, length(file) + 2); text = rest; sub(/^[0-9]+:/, "", text)
  for (name in proof) if (index(text, name)) next
  ok = 0; left = text
  for (i = 1; i <= count; i++) if (file == path[i] && (whole[i] || index(text, phrase[i]))) {
    ok = 1; used[i]++; at = index(left, phrase[i])
    if (whole[i]) left = ""
    else if (at) left = substr(left, 1, at - 1) " " substr(left, at + length(phrase[i]))
  }
  if (claims != "" && tolower(left) ~ tolower(claims)) ok = 0
  if (!ok) print file ":" substr(rest, 1, 150) " <- " fault " (or explain it in " list ")"
}
END {
  for (i = 1; i <= count; i++) {
    if (path[i] == "") continue
    if (whole[i] && used[i] + 0 != phrase[i] + 0) wrong(path[i] " has " used[i] + 0 " such lines, not " phrase[i] + 0 ": read what changed, then correct the count")
    else if (!used[i]) wrong("this line matches nothing, remove it: " raw[i])
    else if (!whole[i] && used[i] > 1) wrong("this phrase explains " used[i] " lines, not one: " raw[i])
  }
}
