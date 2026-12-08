typeDiagram

# Values of the language field in sharplsp/loadProgress. [PERF-PROGRESSIVE-LOAD]
union LoadProgressLanguage {
  csharp
  fsharp
}

# Project and language progress phases; the editor can display loading
# before any compiler step arrives.
union LoadProgressPhase {
  restoring
  loading
  loaded
  ready
  failed
}

# The editor's normalized notification. The parser defaults omitted counts
# on ready/failed to zero and uses the union tags as the wire strings.
type LoadProgressNotification {
  solutionPath: String
  language: LoadProgressLanguage
  phase: LoadProgressPhase
  project: Option<String>
  done: Int
  total: Int
  message: Option<String>
  loadId: Option<Int>
}
