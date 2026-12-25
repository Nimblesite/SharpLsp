# Checks lines found in the repository (`path:line:text` on stdin) against a list of explained ones. Prints each failure.
#   -v allow=FILE   lines `path | phrase | reason`. The path is one file, never a pattern. The phrase is at least 12 characters
#                   long and on exactly one such line; it explains its own words there and nothing else. Or it is `N lines`, for
#                   a document whose subject is proofs: then the file holds exactly N such lines, so the next one added has to
#                   be read.
#   -v claims=ERE   what makes a line need an explanation, looked for again in the words no phrase explains. May be left out.
#   -v tied=FILE    proof files; a line that names one of them needs no explanation. May be left out.
#   -v idle=FILE    proof files that prove nothing yet; a line that names one of them needs one, whatever else it names.
#   -v files=FILE   every file of the repository: a name, or the end of a path, stands for a file only when no other ends so.
#   -v fault=TEXT   what is wrong with a line that nothing explains.
function trimmed(s) { gsub(/^[ \t]+|[ \t]+$/, "", s); return s }
function wrong(s) { print list ": " s }
function base(s) { sub(/.*\//, "", s); return s }
# A path in the text, also in a link, as the repository spells it: relative, or to a page of the repository's host.
function spelled(s) { sub(/^.*\/(blob|tree|raw)\/[^\/]+\//, "", s); sub(/^(\.*\/)+/, "", s); sub(/\.+$/, "", s); return s }
BEGIN {
  list = base(allow)
  if (tied != "") while ((getline line < tied) > 0) { proof[line] = 1; wanted[base(line)] = 1 }
  if (idle != "") while ((getline line < idle) > 0) { empty[line] = 1; wanted[base(line)] = 1 }
  if (files != "") while ((getline line < files) > 0) if (base(line) in wanted) {
    exact[line] = 1
    for (end = line; sub(/^[^\/]*\//, "", end);) if (end in ending) ending[end] = ""; else ending[end] = line
  }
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
  why = ""; cited = 0; words = split(text, word, /[^A-Za-z0-9_.\/@+~-]+/)
  for (i = 1; i <= words; i++) {
    name = spelled(word[i]); cites = (name in exact) ? name : (name in ending) ? ending[name] : ""
    if (cites in proof) cited = 1
    else if (cites in empty) why = "names " cites ", which proves nothing about shipped code"
    else if (cites == "" && base(name) in wanted) why = "names " name ", which is not the path of one file"
  }
  if (cited && why == "") next
  ok = 0; left = text
  for (i = 1; i <= count; i++) if (file == path[i] && (whole[i] || index(text, phrase[i]))) {
    ok = 1; used[i]++; at = index(left, phrase[i])
    if (whole[i]) left = ""
    else if (at) left = substr(left, 1, at - 1) " " substr(left, at + length(phrase[i]))
  }
  if (claims != "" && tolower(left) ~ tolower(claims)) ok = 0
  if (!ok) print file ":" substr(rest, 1, 150) " <- " (why == "" ? fault : why) " (or explain it in " list ")"
}
END {
  for (i = 1; i <= count; i++) {
    if (path[i] == "") continue
    if (whole[i] && used[i] + 0 != phrase[i] + 0) wrong(path[i] " has " used[i] + 0 " such lines, not " phrase[i] + 0 ": read what changed, then correct the count")
    else if (!used[i]) wrong("this line matches nothing, remove it: " raw[i])
    else if (!whole[i] && used[i] > 1) wrong("this phrase explains " used[i] " lines, not one: " raw[i])
  }
}
