import 'package:merman/merman.dart';

void main() => runThemeAuthoringContractTests();

void runThemeAuthoringContractTests() {
  const original = '{\r\n  "schema_version": 2, "name": "雪"\r\n}\r\n';
  const document = MermanThemeDocument.fromJsonText(original);
  final edit = document.jsonObject..['name'] = 'Edited';
  final edited = MermanThemeDocument.fromJson(edit);
  edit['name'] = 'Later';
  if (document.jsonText != original ||
      document.jsonObject['name'] != '雪' ||
      edited.jsonObject['name'] != 'Edited') {
    throw StateError('theme document lost its original or edited text');
  }
  const malformed = '{\n  "schema_version": ]\n}';
  if (const MermanThemeDocument.fromJsonText(malformed).jsonText != malformed) {
    throw StateError('theme document changed malformed input');
  }

  final resolved = <String, Object?>{'appearance': 'dark'};
  final notice = <String, Object?>{'kind': 'future_notice', 'value': true};
  final success = MermanThemeResolution.fromJson({
    'ok': true,
    'resolved': resolved,
    'notices': [notice],
    'future_field': 42,
  });
  resolved['appearance'] = 'light';
  notice.clear();
  if (success is! MermanThemeResolutionSuccess ||
      success.resolved['appearance'] != 'dark' ||
      success.notices.single['kind'] != 'future_notice' ||
      success.jsonObject['future_field'] != 42) {
    throw StateError('theme resolution lost known or additional fields');
  }
  for (final mutate in <void Function()>[
    () => success.jsonObject.clear(),
    () => success.resolved.clear(),
    () => success.notices.clear(),
    () => success.notices.single.clear(),
  ]) {
    try {
      mutate();
    } on UnsupportedError {
      continue;
    }
    throw StateError('theme resolution was mutable');
  }

  final diagnostic = MermanThemeResolution.fromJson({
    'ok': false,
    'message': 'invalid theme',
    'path': 'seed.accent',
    'line': null,
    'column': null,
  });
  if (diagnostic is! MermanThemeResolutionDiagnostic ||
      diagnostic.message != 'invalid theme' ||
      diagnostic.path != 'seed.accent' ||
      diagnostic.line != null ||
      diagnostic.column != null) {
    throw StateError('theme resolution lost its diagnostic');
  }
  for (final invalid in <Map<String, Object?>>[
    {'ok': 'true', 'resolved': {}, 'notices': []},
    {'ok': true, 'resolved': []},
    {
      'ok': true,
      'resolved': {},
      'notices': ['invalid'],
    },
    {'ok': false, 'message': 'invalid theme', 'line': '3'},
  ]) {
    try {
      MermanThemeResolution.fromJson(invalid);
    } on MermanException {
      continue;
    }
    throw StateError('accepted malformed theme resolution: $invalid');
  }
  print('Flutter Theme v2 authoring contract tests passed');
}
