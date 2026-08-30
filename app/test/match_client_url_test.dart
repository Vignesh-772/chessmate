import 'dart:async';

import 'package:chessmate/features/play_online/match_client.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:stream_channel/stream_channel.dart';
import 'package:web_socket_channel/web_socket_channel.dart';

/// The socket URL the client actually dials.
///
/// These exist because the URL was wrong in production and right in
/// development, so nothing anybody ran locally could have caught it. A dev
/// server carries an explicit port and a real host does not, and that single
/// difference is what broke it — so every case below states which side of that
/// line it is on.
void main() {
  /// Captures the URI without opening anything.
  Uri dialled(String baseUrl, {int? build, String? platform}) {
    late Uri captured;
    MatchClient(
      baseUrl: baseUrl,
      accessToken: 'tok',
      buildNumber: build ?? 47,
      // Always passed: the default reads the host platform, which would make
      // these assertions depend on the machine running them.
      platform: platform ?? 'android',
      connector: (uri) {
        captured = uri;
        return _NeverChannel();
      },
    ).open();
    return captured;
  }

  group('the port is always explicit', () {
    test('a real https host is dialled on 443, not on 0', () {
      // Dart knows a default port for http and https and for nothing else, so
      // `Uri.port` on a portless wss URL returns 0. dart:io rewrites the URL to
      // https for the handshake and carries that 0 through, producing
      // `https://host:0/v1/ws` — which is what shipped, and what never upgraded.
      final uri = dialled('https://api.chessmate.vickyapp.in');
      expect(uri.scheme, 'wss');
      expect(
        uri.port,
        443,
        reason: 'a portless wss URL reports port 0, and dialling port 0 is how '
            'the socket silently failed for every user in production',
      );
      expect(uri.hasPort, isTrue, reason: 'the port must survive Uri.toString');
      expect(uri.toString(), startsWith('wss://api.chessmate.vickyapp.in:443/v1/ws?'));
    });

    test('a dev host keeps the port it was given', () {
      // The case that always worked, kept so a future "simplification" that
      // drops the explicit port fails here rather than in the store.
      final uri = dialled('http://localhost:8080');
      expect(uri.scheme, 'ws');
      expect(uri.port, 8080);
    });

    test('a socket base is accepted as readily as an api base', () {
      // Callers have passed both. Neither may produce port 0.
      expect(dialled('wss://api.chessmate.vickyapp.in').port, 443);
      expect(dialled('ws://localhost:8080').port, 8080);
    });

    test('an explicit non-standard port is not overridden', () {
      expect(dialled('https://staging.example.com:8443').port, 8443);
    });
  });

  group('what the version gate reads', () {
    test('the build number is the one that was passed', () {
      // It defaulted to a literal 1, and no caller passed it — so every
      // install, on every version, told the server it was build 1. Harmless
      // until the floor is raised, at which point it locks out everybody.
      expect(dialled('https://api.example.com', build: 47).queryParameters['build'], '47');
    });

    test('the platform is the one that was passed', () {
      // It defaulted to 'android', so an iPhone was gated against the Android
      // floor — `min_supported_build.for_platform` reads this.
      expect(
        dialled('https://api.example.com', platform: 'ios').queryParameters['platform'],
        'ios',
      );
    });

    test('the path is the endpoint, whatever the base carried', () {
      final uri = dialled('https://api.example.com/some/prefix');
      expect(uri.path, '/v1/ws');
    });

    test('the token is carried as a query parameter, encoded', () {
      final uri = dialled('https://api.example.com');
      expect(uri.queryParameters['token'], 'tok');
    });
  });
}

/// A channel that goes nowhere, so `open()` builds the URL without any I/O.
///
/// Nothing here ever completes on purpose. A closing stream would run the
/// reconnect path and a rejecting `ready` would arm a backoff timer, and either
/// would outlive the test that started it — these assertions are about the URL
/// and nothing else.
class _NeverChannel with StreamChannelMixin<dynamic> implements WebSocketChannel {
  final _incoming = StreamController<dynamic>.broadcast();

  @override
  Stream<dynamic> get stream => _incoming.stream;

  @override
  Future<void> get ready => Completer<void>().future;

  @override
  WebSocketSink get sink => _NullSink();

  @override
  int? get closeCode => null;

  @override
  String? get closeReason => null;

  @override
  String? get protocol => null;
}

class _NullSink implements WebSocketSink {
  @override
  void add(dynamic data) {}

  @override
  Future<void> close([int? closeCode, String? closeReason]) async {}

  @override
  void addError(Object error, [StackTrace? stackTrace]) {}

  @override
  Future<void> addStream(Stream<dynamic> stream) async {}

  @override
  Future<void> get done => Future.value();
}
