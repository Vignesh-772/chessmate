import 'dart:convert';

import 'package:chessmate/core/auth/auth_client.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

const sessionBody = '''
{
  "access_token": "access-1",
  "refresh_token": "refresh-1",
  "expires_in": 900,
  "user": {
    "id": "11111111-1111-1111-1111-111111111111",
    "display_name": "Player",
    "age_bracket": "under_13",
    "is_guest": true,
    "may_use_voice": false
  }
}
''';

AuthClient clientReturning(
  int status,
  String body, {
  void Function(http.Request)? inspect,
}) =>
    AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((request) async {
        inspect?.call(request);
        return http.Response(body, status);
      }),
    );

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() => SharedPreferences.setMockInitialValues({}));

  test('a guest sign-in stores the session', () async {
    final client = clientReturning(200, sessionBody);
    expect(await client.signInAsGuest(AgeBracket.under13), isTrue);

    expect(client.isSignedIn, isTrue);
    expect(client.account!.isGuest, isTrue);
    expect(client.account!.mayUseVoice, isFalse,
        reason: 'the server decides this, not us');

    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getString('refresh_token'), 'refresh-1');
  });

  test('the device id is stable across sign-ins', () async {
    final first = await AuthClient.deviceId();
    final second = await AuthClient.deviceId();
    expect(first, second);
    expect(first.length, 32);
    expect(RegExp(r'^[a-z0-9]+$').hasMatch(first), isTrue,
        reason: 'the server requires an opaque alphanumeric id');
  });

  test('the age bracket is sent, and no birthdate is', () async {
    Map<String, dynamic>? sent;
    final client = clientReturning(200, sessionBody, inspect: (request) {
      sent = jsonDecode(request.body) as Map<String, dynamic>;
    });
    await client.signInAsGuest(AgeBracket.adult, displayName: 'Ada');

    expect(sent!['age_bracket'], 'adult');
    expect(sent!['display_name'], 'Ada');
    expect(sent!.containsKey('date_of_birth'), isFalse);
    expect(sent!.containsKey('birthday'), isFalse);
  });

  test('a refused sign-in surfaces the server\'s own message', () async {
    final client = clientReturning(
      400,
      '{"error":"age_bracket_required","message":"a new account must state its age bracket"}',
    );
    expect(await client.signInAsGuest(AgeBracket.adult), isFalse);
    expect(client.lastError, contains('age bracket'));
    expect(client.isSignedIn, isFalse);
  });

  test('an unreachable server is reported as such, not as a rejection',
      () async {
    final client = AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((_) async => throw Exception('offline')),
    );
    expect(await client.signInAsGuest(AgeBracket.adult), isFalse);
    expect(client.lastFailure, AuthFailure.unreachable);
    expect(client.canRetry, isTrue,
        reason: 'nobody answered, so trying again could plausibly work');
  });

  test('a rejection is not offered a retry', () async {
    // Retrying something the server has already refused teaches people to
    // press buttons that will never work.
    final client = clientReturning(401, '{"error":"bad_identity"}');
    expect(await client.signInAsGuest(AgeBracket.adult), isFalse);
    expect(client.lastFailure, AuthFailure.rejected);
    expect(client.canRetry, isFalse);
  });

  test('a missing age bracket is its own kind of failure', () async {
    // The interface has to tell "ask them their age" apart from "something
    // went wrong", because only one of those has a next step.
    final client = clientReturning(
      400,
      '{"error":"age_bracket_required","message":"a new account must state its age bracket"}',
    );
    expect(await client.signInAsGuest(AgeBracket.adult), isFalse);
    expect(client.lastFailure, AuthFailure.ageBracketRequired);
  });

  test('a stored refresh token restores the session', () async {
    SharedPreferences.setMockInitialValues({'refresh_token': 'refresh-0'});
    final client = clientReturning(200, sessionBody);
    expect(await client.restore(), isTrue);
    expect(client.accessToken, 'access-1');
  });

  test('a rejected refresh token is discarded rather than retried', () async {
    // The server revokes the whole chain on reuse, so keeping the token would
    // only produce the same failure on every launch.
    SharedPreferences.setMockInitialValues({'refresh_token': 'stale'});
    final client = clientReturning(401, '{"error":"refresh_token_reused"}');
    expect(await client.restore(), isFalse);

    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getString('refresh_token'), isNull);
  });

  test('signing out forgets everything', () async {
    final client = clientReturning(200, sessionBody);
    await client.signInAsGuest(AgeBracket.adult);
    await client.signOut();

    expect(client.isSignedIn, isFalse);
    expect(client.account, isNull);
    final prefs = await SharedPreferences.getInstance();
    expect(prefs.getString('refresh_token'), isNull);
  });
}
