'use strict';

const assert = require('node:assert/strict');
const test = require('node:test');
const { readFile } = require('node:fs/promises');
const { Language, Parser, Query } = require('web-tree-sitter');
const grammar = require('../../tree-sitter.json');

const languagePromise = (async () => {
  await Parser.init();
  return Language.load(require.resolve('../../tree-sitter-mermaid.wasm'));
})();

test('language WASM excludes platform-specific compiler metadata', async () => {
  const bytes = await readFile(require.resolve('../../tree-sitter-mermaid.wasm'));
  const module = await WebAssembly.compile(bytes);
  assert.equal(WebAssembly.Module.customSections(module, 'producers').length, 0);
});

test('language WASM loads with ABI 15 and parses Mermaid', async () => {
  const language = await languagePromise;
  assert.equal(language.abiVersion, 15);
  const [major_version, minor_version, patch_version] = grammar.metadata.version.split('.').map(Number);
  assert.deepEqual(language.metadata, { major_version, minor_version, patch_version });

  const parser = new Parser();
  parser.setLanguage(language);
  const tree = parser.parse('flowchart TD\nA --> B\n');
  assert.equal(tree.rootNode.type, 'source_file');
  assert.equal(tree.rootNode.hasError, false);
  assert.equal(tree.rootNode.namedChildren[0].type, 'flowchart_diagram');
  tree.delete();
  parser.delete();
});

test('frontmatter keeps original YAML and fence capture ranges', async () => {
  const language = await languagePromise;
  const parser = new Parser().setLanguage(language);
  const highlights = await readFile(require.resolve('../../queries/portable/highlights.scm'), 'utf8');
  const query = new Query(language, highlights);
  const indent = ' \t\u2003';
  const yaml = [`${indent}title: |`, `${indent}  ---`, `${indent}  雪😀`];
  try {
    for (const newline of ['\n', '\r\n', '\r']) {
      const source = [
        `\ufeff${indent}---\u2003 `,
        ...yaml,
        `${indent}---\u00a0`,
        '\u202f',
        '  info',
      ].join(newline);
      const tree = parser.parse(source);
      try {
        const [frontmatter, diagram] = tree.rootNode.namedChildren;
        assert.equal(tree.rootNode.hasError, false, JSON.stringify(source));
        assert.equal(frontmatter.type, 'frontmatter');
        assert.equal(diagram.type, 'info_diagram');
        assert.equal(diagram.startIndex, source.lastIndexOf('info'));
        assert.deepEqual(
          frontmatter.namedChildren.map((node) => [node.type, node.text]),
          [
            ['frontmatter_delimiter', '---'],
            ['frontmatter_body', yaml.map((line) => `${line}${newline}`).join('')],
            ['frontmatter_delimiter', '---'],
          ],
        );
        assert.deepEqual(query.captures(frontmatter).map(({ name, node }) => [name, node.text]), [
          ['punctuation.special', '---'],
          ...yaml.map((line) => ['attribute', line]),
          ['punctuation.special', '---'],
        ]);
      } finally {
        tree.delete();
      }
    }
  } finally {
    query.delete();
    parser.delete();
  }
});

test('frontmatter injection and fold queries match delimiter-free body and block ranges', async () => {
  const language = await languagePromise;
  const parser = new Parser().setLanguage(language);
  const source = [
    '  ---',
    '  title: Sample',
    '  config:',
    '    theme: neutral',
    '  ---',
    'info',
    '',
  ].join('\r\n');
  const expectedBody = [
    '  title: Sample',
    '  config:',
    '    theme: neutral',
    '',
  ].join('\r\n');
  const tree = parser.parse(source);
  try {
    assert.equal(tree.rootNode.hasError, false);
    const [frontmatter] = tree.rootNode.namedChildren;
    assert.equal(frontmatter.type, 'frontmatter');

    for (const profile of ['helix', 'neovim', 'portable', 'zed']) {
      const querySource = await readFile(
        require.resolve(`../../queries/${profile}/injections.scm`),
        'utf8',
      );
      const query = new Query(language, querySource);
      try {
        const matches = query.matches(frontmatter).map((match) => ({
          language: match.setProperties?.['injection.language'],
          combined: match.setProperties?.['injection.combined'],
          captures: match.captures.map(({ name, node }) => [name, node.type, node.text]),
        }));
        assert.deepEqual(
          matches,
          [
            {
              language: 'yaml',
              combined: undefined,
              captures: [['injection.content', 'frontmatter_body', expectedBody]],
            },
          ],
          `${profile}/injections.scm`,
        );
      } finally {
        query.delete();
      }
    }

    const foldsSource = await readFile(
      require.resolve('../../queries/neovim/folds.scm'),
      'utf8',
    );
    const foldsQuery = new Query(language, foldsSource);
    try {
      const folds = foldsQuery
        .captures(tree.rootNode)
        .map(({ name, node }) => [name, node.type, node.startIndex, node.endIndex]);
      assert.deepEqual(folds, [
        ['fold', 'frontmatter', frontmatter.startIndex, frontmatter.endIndex],
      ]);
    } finally {
      foldsQuery.delete();
    }
  } finally {
    tree.delete();
    parser.delete();
  }
});

test('frontmatter accepts a BOM at the start of an included range', async () => {
  const parser = new Parser().setLanguage(await languagePromise);
  const prefix = '```mermaid\n';
  const body = '\ufeff  ---\n  title: Sample\n  ---\ninfo\n';
  const tree = parser.parse(`${prefix}${body}\`\`\`\n`, null, {
    includedRanges: [{
      startIndex: prefix.length,
      endIndex: prefix.length + body.length,
      startPosition: { row: 1, column: 0 },
      endPosition: { row: 5, column: 0 },
    }],
  });
  try {
    assert.equal(tree.rootNode.hasError, false);
    assert.deepEqual(tree.rootNode.namedChildren.map((node) => node.type), [
      'bom', 'frontmatter', 'info_diagram',
    ]);
  } finally {
    tree.delete();
    parser.delete();
  }
});

test('invalid frontmatter boundaries do not produce a frontmatter node', async () => {
  const parser = new Parser().setLanguage(await languagePromise);
  try {
    for (const source of [
      '---\r\n---\r\ninfo\r\n',
      '---\ntitle: Sample\n---',
      '---\ntitle: Sample\n---  ',
      '---\ntitle: Sample\n',
      '--- title: Sample\n---\ninfo\n',
      ' \t---\n \ttitle: Sample\n\t ---\ninfo\n',
      '\ufeff\ufeff---\ntitle: Sample\n---\ninfo\n',
      '\n---\ntitle: Sample\n---\ninfo\n',
      '%% comment\n---\ntitle: Sample\n---\ninfo\n',
    ]) {
      const tree = parser.parse(source);
      try {
        assert.equal(tree.rootNode.hasError, true, JSON.stringify(source));
        assert.deepEqual(tree.rootNode.descendantsOfType('frontmatter'), [], JSON.stringify(source));
        if (source.includes('info')) {
          assert.equal(tree.rootNode.lastNamedChild.type, 'info_diagram', JSON.stringify(source));
        }
      } finally {
        tree.delete();
      }
    }
  } finally {
    parser.delete();
  }
});

test('incremental edits reselect the frontmatter closing fence', async () => {
  const parser = new Parser().setLanguage(await languagePromise);
  const source = '---\ntitle: Sample\n  ---\n---\ninfo\n';
  const tree = parser.parse(source);
  const fence = source.indexOf('  ---');
  try {
    assert.equal(tree.rootNode.hasError, false);
    tree.edit({
      startIndex: fence,
      oldEndIndex: fence + 2,
      newEndIndex: fence,
      startPosition: { row: 2, column: 0 },
      oldEndPosition: { row: 2, column: 2 },
      newEndPosition: { row: 2, column: 0 },
    });
    const edited = source.slice(0, fence) + source.slice(fence + 2);
    const incremental = parser.parse(edited, tree);
    const fresh = parser.parse(edited);
    try {
      const frontmatter = incremental.rootNode.firstNamedChild;
      assert.equal(frontmatter.type, 'frontmatter');
      assert.equal(frontmatter.endIndex, fence + 3);
      assert.equal(incremental.rootNode.toString(), fresh.rootNode.toString());
    } finally {
      fresh.delete();
      incremental.delete();
    }
  } finally {
    tree.delete();
    parser.delete();
  }
});

test('Flowchart and Swimlane lexical boundaries keep their portable highlight spans', async () => {
  const language = await languagePromise;
  const parser = new Parser();
  parser.setLanguage(language);
  const highlights = await readFile(require.resolve('../../queries/portable/highlights.scm'), 'utf8');
  const query = new Query(language, highlights);

  const cases = [
    ['A --> B', [['variable', 'A'], ['operator', '-->'], ['variable', 'B']]],
    ['A ...- B', [['variable', 'A'], ['operator', '...-'], ['variable', 'B']]],
    ['1.->B', [['variable', '1'], ['operator', '.->'], ['variable', 'B']]],
    ['1.5-.->B', [['variable', '1.5'], ['operator', '-.->'], ['variable', 'B']]],
    ['A...-B', [['variable', 'A...-B']]],
    ['A&B', [['variable', 'A&B']]],
    ['A & B', [['variable', 'A'], ['variable', 'B']]],
    ['A\u00a0&\u2003B', [['variable', 'A'], ['variable', 'B']]],
    ['A--No-->B', [['variable', 'A'], ['operator', '--'], ['string', 'N'], ['operator', 'o-->'], ['variable', 'B']]],
    ['A--Nox-->B', [['variable', 'A'], ['operator', '--'], ['string', 'No'], ['operator', 'x-->'], ['variable', 'B']]],
    ['A--No -->B', [['variable', 'A'], ['operator', '--'], ['string', 'No '], ['operator', '-->'], ['variable', 'B']]],
    ['A--"No"-->B', [['variable', 'A'], ['operator', '--'], ['string', '"No"'], ['operator', '-->'], ['variable', 'B']]],
    ['./a-->./b', [['variable', './a'], ['operator', '-->'], ['variable', './b']]],
  ];

  try {
    for (const header of ['flowchart LR', 'swimlane-beta LR']) {
      for (const [statement, expected] of cases) {
        const source = `${header}\n${statement}\n`;
        const tree = parser.parse(source);
        try {
          assert.equal(tree.rootNode.hasError, false, source);
          const captures = query.captures(tree.rootNode)
            .filter(({ node }) => node.startPosition.row === 1)
            .map(({ name, node }) => [name, node.text]);
          assert.deepEqual(captures, expected, source);
        } finally {
          tree.delete();
        }
      }
    }
  } finally {
    query.delete();
    parser.delete();
  }
});

test('flow directions keep comment and winning value highlight ranges in WASM', async () => {
  const language = await languagePromise;
  const parser = new Parser().setLanguage(language);
  const source = [
    'flowchart TD',
    'subgraph S',
    'direction',
    '%% gap',
    'LRfoo --> B',
    'direction LR direction TBfoo direction TBbar',
    'direction',
    '%% no value follows',
    'Other --> B',
    'direction LR direction',
    '  %% direction BT',
    'TBfoo --> B',
    'end',
    '',
  ].join('\r\n');
  const tree = parser.parse(source);
  const highlights = await readFile(require.resolve('../../queries/portable/highlights.scm'), 'utf8');
  const query = new Query(language, highlights);
  try {
    assert.equal(tree.rootNode.hasError, false);
    const [subgraph] = tree.rootNode.descendantsOfType('flow_subgraph');
    const captures = subgraph.namedChildren.filter((node) => node.type === 'flow_line_item')
      .flatMap((item) => query.captures(item))
      .map(({ name, node }) => [name, node.text, node.startPosition.row, node.startPosition.column]);
    assert.deepEqual(captures, [
      ['keyword', 'direction', 2, 0],
      ['comment', '%% gap', 3, 0],
      ['constant', 'LR', 4, 0],
      ['keyword', 'direction', 5, 29],
      ['constant', 'TB', 5, 39],
      ['variable', 'direction', 6, 0],
      ['comment', '%% no value follows', 7, 0],
      ['variable', 'Other', 8, 0],
      ['operator', '-->', 8, 6],
      ['variable', 'B', 8, 10],
      ['keyword', 'direction', 9, 13],
      ['comment', '%% direction BT', 10, 2],
      ['constant', 'TB', 11, 0],
    ]);
  } finally {
    query.delete();
    tree.delete();
    parser.delete();
  }
});

for (const [family, source] of [
  ['agentflow', 'agentflow-beta\nflow Team\nA@{shape: task, label: "Resolve"} --> B\nend\n'],
  ['usecase', 'usecase-beta\nactor User\nLogin(Sign in)\nUser --> Login\nLogin ..> : include Verify\n'],
]) {
  test(`language WASM parses ${family} with its structured root`, async () => {
    const parser = new Parser();
    parser.setLanguage(await languagePromise);
    const tree = parser.parse(source);
    assert.equal(tree.rootNode.hasError, false);
    assert.equal(tree.rootNode.namedChildren[0].type, `${family}_diagram`);
    tree.delete();
    parser.delete();
  });
}
