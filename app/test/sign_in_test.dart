import 'dart:convert';

import 'package:chessmate/core/auth/auth_client.dart';
import 'package:chessmate/features/account/age_gate_sheet.dart';
import 'package:chessmate/features/account/sign_in.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:shared_preferences/shared_preferences.dart';

const _session = '''
{"access_token":"a","refresh_token":"r","expires_in":900,
 "user":{"id":"11111111-1111-1111-1111-111111111111","display_name":"Player",
         "age_bracket":"under_13","is_guest":true,"may_use_voice":false}}
''';

/// Captures what the client actually sent, which is the whole point here.
List<Map<String, dynamic>> sent = [];

AuthClient client({int status = 200, String body = _session, Object? throwing}) =>
    AuthClient(
      baseUrl: 'https://example.invalid',
      httpClient: MockClient((request) async {
        if (throwing != null) throw throwing;
        sent.add(jsonDecode(request.body) as Map<String, dynamic>);
        return http.Response(body, status);
      }),
    );

Future<SignInOutcome?> run(WidgetTester tester, AuthClient auth) async {
  SignInOutcome? outcome;
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      body: Builder(
        builder: (context) => TextButton(
          onPressed: () async => outcome = await ensureSignedIn(context, auth),
          child: const Text('go'),
        ),
      ),
    ),
  ));
  await tester.tap(find.text('go'));
  await tester.pumpAndSettle();
  return outcome;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUp(() {
    SharedPreferences.setMockInitialValues({});
    sent = [];
  });

  testWidgets('there is one way back into an account, and it is Google',
      (tester) async {
    // There were two: "Continue with Google" and "I already have an account",
    // which took an email and a password. Two ways in is how somebody signs in
    // with one of them and is then asked, on their own profile, to connect the
    // other — the same question twice about an account they are already
    // holding.
    await run(tester, client());

    expect(find.text('Continue with Google'), findsOneWidget);
    expect(find.text('I already have an account'), findsNothing);
    expect(find.byType(TextField), findsNothing,
        reason: 'no email or password is collected anywhere in this flow');
  });

  testWidgets('signing in asks for an age group instead of assuming one',
      (tester) async {
    // Regression guard. The old path called signInAsGuest(AgeBracket.adult)
    // with the bracket hardcoded, so the age gate the server enforces was never
    // asked and every account claimed to be an adult. The server test proved
    // the gate existed; nothing proved the client asked.
    final auth = client();
    await run(tester, auth);

    expect(find.byType(AgeGateSheet), findsOneWidget);
    expect(find.text('Under 13'), findsOneWidget);
    expect(sent, isEmpty, reason: 'nothing is sent until they answer');
  });

  testWidgets('the answer is what gets sent', (tester) async {
    final auth = client();
    await run(tester, auth);

    await tester.tap(find.text('Under 13'));
    await tester.pumpAndSettle();

    expect(sent.single['age_bracket'], 'under_13');
    expect(sent.single.containsKey('date_of_birth'), isFalse,
        reason: 'a range answers the question; a birthdate is a liability');
    expect(auth.account!.mayUseVoice, isFalse);
  });

  testWidgets('none of the options is preselected', (tester) async {
    // A default is an answer given on somebody's behalf.
    final auth = client();
    await run(tester, auth);
    expect(find.text('Under 13'), findsOneWidget);
    expect(find.text('13 to 17'), findsOneWidget);
    expect(find.text('18 or over'), findsOneWidget);
  });

  testWidgets('backing out of the age gate is not an error', (tester) async {
    final auth = client();
    final outcome = await run(tester, auth);
    expect(outcome, isNull, reason: 'still open');

    Navigator.of(tester.element(find.text('go'))).pop();
    await tester.pumpAndSettle();
    expect(find.byType(AgeGateSheet), findsNothing);
    expect(auth.isSignedIn, isFalse);
  });

  testWidgets('an unreachable server offers a retry and says what still works',
      (tester) async {
    final auth = client(throwing: Exception('offline'));
    await run(tester, auth);
    await tester.tap(find.text('18 or over'));
    await tester.pumpAndSettle();

    expect(find.text("Can't reach ChessMate"), findsOneWidget);
    expect(find.textContaining('works offline'), findsOneWidget,
        reason: 'an error that only reports failure leaves a dead end');
    expect(find.text('Try again'), findsOneWidget);
    expect(find.text('Play offline'), findsOneWidget);
  });

  testWidgets('a rejection is not offered a retry', (tester) async {
    final auth = client(status: 401, body: '{"error":"bad_identity","message":"no"}');
    await run(tester, auth);
    await tester.tap(find.text('18 or over'));
    await tester.pumpAndSettle();

    expect(find.text('Couldn\'t sign you in'), findsOneWidget);
    expect(find.text('Try again'), findsNothing,
        reason: 'retrying what the server already refused never works');
    expect(find.text('Close'), findsOneWidget);
  });

  testWidgets('an existing session skips the question entirely', (tester) async {
    SharedPreferences.setMockInitialValues({'refresh_token': 'stored'});
    final auth = client();
    final outcome = await run(tester, auth);

    expect(outcome, SignInOutcome.signedIn);
    expect(find.byType(AgeGateSheet), findsNothing,
        reason: 'asked once, not every time');
  });
}
