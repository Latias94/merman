#import "@preview/merman:0.7.0": mermaid, mermaid-profile

#mermaid(
  "flowchart TD\nA --> B",
  profile: mermaid-profile(options: (version: 4)),
  document-context: true,
)
