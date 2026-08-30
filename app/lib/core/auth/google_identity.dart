import 'package:google_sign_in/google_sign_in.dart';

/// Why the Google account chooser did not hand back an identity token.
///
/// The distinction is for the interface, not the log. "You closed the sheet"
/// deserves silence, "this build has no OAuth client" deserves a message we
/// wrote, and showing the same thing for both either nags somebody who chose to
/// back out or hides a misconfiguration behind what looks like their decision.
enum GoogleTrouble {
  /// The sheet was dismissed. Not an error, and must never be reported as one.
  cancelled,

  /// No OAuth client, an unregistered signing certificate, or a
  /// `serverClientId` this build was not given. The player can do nothing about
  /// any of them; we can do something about all three.
  misconfigured,

  /// Play Services missing or too old, or no activity to show the sheet on.
  unavailable,

  /// Signed in, and no id token came back. On Android this is almost always a
  /// missing `serverClientId` — the SDK will happily authenticate without one
  /// and simply omit the token the server needs.
  noToken,

  /// Something else went wrong. Worth a retry.
  failed,
}

/// A Google identity token, or why there isn't one.
typedef GoogleAttempt = ({String? idToken, GoogleTrouble? trouble});

/// A source of Google identity tokens.
///
/// Nothing above this interface imports `google_sign_in`. The plugin is one
/// implementation of "produce a token the server will believe", the same way
/// `EngineAdapter` keeps `DartEngine` out of the UI (ADR 0006) — and it is what
/// makes the sign-in flow testable at all, because the plugin has no registered
/// platform channel under `flutter_test` and would throw on the first call.
abstract interface class GoogleIdentitySource {
  /// Shows the account chooser.
  Future<GoogleAttempt> signIn();

  /// Forgets the chosen account, so the next sign-in asks again.
  Future<void> signOut();
}

/// The real one, backed by the plugin.
class PluginGoogleIdentitySource implements GoogleIdentitySource {
  PluginGoogleIdentitySource({String? serverClientId, String? iosClientId})
    : _serverClientId = serverClientId ?? _defaultServerClientId,
      _iosClientId = iosClientId ?? _defaultIosClientId;

  /// The **Web** OAuth client id, despite this being a phone.
  ///
  /// It is what the id token is minted *for*: without it Android returns a
  /// token addressed to nobody, and the server rejects it as
  /// `WrongAudience` — or, worse, returns no token at all. The server checks
  /// this value, so the two have to be configured together or sign-in fails in
  /// a way that names neither side.
  static const _defaultServerClientId = String.fromEnvironment(
    'CHESSMATE_GOOGLE_SERVER_CLIENT_ID',
  );

  /// The **iOS** OAuth client id. Normally read from `GoogleService-Info.plist`
  /// instead; this is here so a build can override it without editing a plist.
  static const _defaultIosClientId = String.fromEnvironment(
    'CHESSMATE_GOOGLE_IOS_CLIENT_ID',
  );

  final String _serverClientId;
  final String _iosClientId;

  /// `initialize` must be called exactly once and awaited before anything
  /// else. Two things follow from that, and both are load-bearing.
  ///
  /// The future is kept rather than the fact of having called it, so two
  /// sign-in taps in quick succession cannot race past a bool and initialise
  /// twice. And it is *static*, because what it guards is the plugin's own
  /// `GoogleSignIn.instance` singleton — a per-instance guard would let a
  /// second `PluginGoogleIdentitySource` initialise the same global a second
  /// time, which the plugin documents as undefined behaviour.
  static Future<void>? _ready;

  bool get isConfigured => _serverClientId.isNotEmpty;

  Future<void> _initialize() => _ready ??= GoogleSignIn.instance.initialize(
    clientId: _iosClientId.isEmpty ? null : _iosClientId,
    serverClientId: _serverClientId.isEmpty ? null : _serverClientId,
  );

  @override
  Future<GoogleAttempt> signIn() async {
    // A build with no client id would open a sheet that cannot succeed. Saying
    // so here is the difference between a bug report we can act on and one that
    // says "Google sign-in doesn't work".
    if (!isConfigured) {
      return (idToken: null, trouble: GoogleTrouble.misconfigured);
    }

    try {
      await _initialize();

      // Not every platform can show a chooser — desktop and web want the
      // rendered button instead. Better to say so than to throw.
      if (!GoogleSignIn.instance.supportsAuthenticate()) {
        return (idToken: null, trouble: GoogleTrouble.unavailable);
      }

      final account = await GoogleSignIn.instance.authenticate();
      final idToken = account.authentication.idToken;
      if (idToken == null || idToken.isEmpty) {
        return (idToken: null, trouble: GoogleTrouble.noToken);
      }
      return (idToken: idToken, trouble: null);
    } on GoogleSignInException catch (e) {
      return (idToken: null, trouble: _troubleFrom(e.code));
    } on Object {
      return (idToken: null, trouble: GoogleTrouble.failed);
    }
  }

  static GoogleTrouble _troubleFrom(GoogleSignInExceptionCode code) =>
      switch (code) {
        GoogleSignInExceptionCode.canceled => GoogleTrouble.cancelled,
        GoogleSignInExceptionCode.interrupted => GoogleTrouble.failed,
        GoogleSignInExceptionCode.clientConfigurationError ||
        GoogleSignInExceptionCode.providerConfigurationError =>
          GoogleTrouble.misconfigured,
        GoogleSignInExceptionCode.uiUnavailable => GoogleTrouble.unavailable,
        _ => GoogleTrouble.failed,
      };

  @override
  Future<void> signOut() async {
    try {
      await _initialize();
      await GoogleSignIn.instance.signOut();
    } on Object {
      // Signing out of Google is a courtesy. Failing it must not stop us
      // forgetting our own session, which is the part that matters.
    }
  }
}
