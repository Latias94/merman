#import "@preview/merman:0.8.0": mermaid, mermaid-profile

#mermaid(
  "flowchart TD\nA --> B",
  profile: mermaid-profile(options: (version: 4)),
  document-context: true,
)
