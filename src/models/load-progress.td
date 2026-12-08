typeDiagram

# The positional workspace/progress MessagePack payload. Order is the wire
# order; target is stamped from the workspace/open payload. [PERF-PROGRESSIVE-LOAD]
type LoadProgressEvent {
  phase: String
  project: String
  done: Int
  total: Int
  target: String
}
