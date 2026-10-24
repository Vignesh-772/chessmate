import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:shared_preferences/shared_preferences.dart';

/// The age brackets the server understands.
///
/// A bracket, never a birthdate: the product needs to know whether voice is
/// allowed, not when somebody was born, and storing the second to answer the
/// first creates a liability we would then have to protect and delete.
enum AgeBracket {
  under13('under_13'),
  under18('under_18'),
  adult('adult');

  const AgeBracket(this.wire);
  final String wire;
}

/// Why a sign-in did not work.
///
/// The distinction matters to the interface, not just the log: "we cannot reach
/// the server" deserves a Retry button and "the server said no" does not, and
/// showing the same message for both teaches people to retry things that will
/// never succeed.
enum AuthFailure {
  /// No answer: no network, server down, DNS not resolving yet.
  unreachable,

  /// We reached it and it refused. Retrying changes nothing.
  rejected,

  /// The server needs an age bracket before it will create the account.
  ageBracketRequired,
}

class Account {
  const Account({
    required this.id,
    required this.displayName,
    required this.isGuest,
    required this.mayUseVoice,
  });

  final String id;
  final String displayName;
  final bool isGuest;

  /// Decided by the server, never here. An old build must not be able to
  /// conclude for itself that a thirteen-year-old may use voice.
  final bool mayUseVoice;

  factory Account.fromJson(Map<String, dynamic> json) => Account(
        id: json['id'] as String,
        displayName: json['display_name'] as String,
        isGuest: json['is_guest'] == true,
        mayUseVoice: json['may_use_voice'] == true,
      );
}

/// Signs in and keeps the session.
class AuthClient extends ChangeNotifier {
  AuthClient({required this.baseUrl, http.Client? httpClient})
      : _http = httpClient ?? http.Client();

  static const _deviceKey = 'device_id';
  static const _refreshKey = 'refresh_token';

  final String baseUrl;
  final http.Client _http;

  String? _accessToken;
  Account? _account;
  String? _lastError;
  AuthFailure? _lastFailure;

  String? get accessToken => _accessToken;
  Account? get account => _account;
  String? get lastError => _lastError;
  AuthFailure? get lastFailure => _lastFailure;

  /// Whether trying again could plausibly work.
  bool get canRetry => _lastFailure == AuthFailure.unreachable;
  bool get isSignedIn => _accessToken != null;

  /// A stable per-install identifier for guest accounts.
  ///
  /// The server treats this as unverified — which is exactly why guests never
  /// get rated play, leaderboards or voice. It keeps local progress attached to
  /// an account; it is not a claim about who anybody is.
  static Future<String> deviceId() async {
    final prefs = await SharedPreferences.getInstance();
    final existing = prefs.getString(_deviceKey);
    if (existing != null) return existing;

    final random = Random.secure();
    final id = List.generate(32, (_) {
      const alphabet = 'abcdefghijklmnopqrstuvwxyz0123456789';
      return alphabet[random.nextInt(alphabet.length)];
    }).join();
    await prefs.setString(_deviceKey, id);
    return id;
  }

  /// Creates the account this device plays on, on first run.
  ///
  /// Not a lesser kind of account: it gets a name, a public id and a rating
  /// immediately. What it does not yet have is a way to be reached from a
  /// different phone, which is what linking an email is for.
  Future<bool> signInAsGuest(AgeBracket bracket, {String? displayName}) async {
    return _exchange('device', await deviceId(), bracket, displayName);
  }

  /// Signs in to an account that already has an email linked.
  ///
  /// Deliberately not reachable from the account flow — that is Google only.
  /// This exists for one caller: the diagnostics screen behind the version
  /// tap, which is how a store reviewer gets into the app without a Google
  /// account on the test device. See `docs/store-review-access.md`.
  ///
  /// No age bracket: the account was created with one, and asking again would
  /// let somebody change the answer that governs whether they may use voice.
  Future<bool> signInWithEmail(String email, String password) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/email/sign-in'),
            headers: {'content-type': 'application/json'},
            body: jsonEncode({'email': email.trim(), 'password': password}),
          )
          .timeout(const Duration(seconds: 15));

      if (response.statusCode != 200) {
        _lastError = _messageFrom(response.body) ??
            'That email and password do not match an account.';
        _lastFailure = AuthFailure.rejected;
        notifyListeners();
        return false;
      }
      await _adopt(response.body);
      return true;
    } on Object {
      _lastError = 'Could not reach ChessMate.';
      _lastFailure = AuthFailure.unreachable;
      notifyListeners();
      return false;
    }
  }

  /// Signs in with a Google identity token.
  ///
  /// The token is minted by the Google SDK and verified by the server against
  /// Google's own published keys — the client is open source, so a token this
  /// app merely *says* is valid means nothing.
  ///
  /// [bracket] is left null on the first attempt on purpose. A returning
  /// account already answered the age question, and asking it again would let
  /// somebody change the answer that governs whether they may use voice. The
  /// server replies `age_bracket_required` when it genuinely has not seen this
  /// identity before, which is the caller's cue to ask and try once more.
  Future<bool> signInWithGoogle(String idToken, {AgeBracket? bracket}) =>
      _exchange('google', idToken, bracket, null);

  /// Signs in with a Sign in with Apple identity token. Same contract as
  /// [signInWithGoogle].
  ///
  /// [displayName] is the name Apple handed over, which it does only on the
  /// first authorisation — so it is sent on the age-gated retry too, because
  /// that retry is the request that actually creates the account.
  Future<bool> signInWithApple(
    String idToken, {
    AgeBracket? bracket,
    String? displayName,
  }) =>
      _exchange('apple', idToken, bracket, displayName);

  /// Attaches a Google identity to the account that is already signed in.
  ///
  /// This is how an account made on one phone becomes reachable from another.
  /// It never creates or swaps accounts: the server refuses a token that
  /// already belongs to somebody else rather than moving it, because taking a
  /// rating history away from whoever had it is not a thing to do quietly.
  Future<bool> linkGoogle(String idToken) =>
      _link('google', idToken, 'That Google account could not be linked.');

  /// Attaches an Apple identity to the account that is already signed in, on
  /// the same terms as [linkGoogle].
  Future<bool> linkApple(String idToken) =>
      _link('apple', idToken, 'That Apple ID could not be linked.');

  Future<bool> _link(String provider, String idToken, String refused) async {
    final token = _accessToken;
    if (token == null) return false;

    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/link'),
            headers: {
              'content-type': 'application/json',
              'Authorization': 'Bearer $token',
            },
            body: jsonEncode({'provider': provider, 'token': idToken}),
          )
          .timeout(const Duration(seconds: 15));

      if (response.statusCode != 200) {
        _lastError = _messageFrom(response.body) ?? refused;
        _lastFailure = AuthFailure.rejected;
        notifyListeners();
        return false;
      }
      // The reply is the updated user, not a new session: linking does not
      // re-issue tokens, so only the account is refreshed here.
      _account = Account.fromJson(
        jsonDecode(response.body) as Map<String, dynamic>,
      );
      _lastError = null;
      _lastFailure = null;
      notifyListeners();
      return true;
    } on Object {
      _lastError = 'Could not reach ChessMate.';
      _lastFailure = AuthFailure.unreachable;
      notifyListeners();
      return false;
    }
  }

  Future<bool> _exchange(
    String provider,
    String token,
    AgeBracket? bracket,
    String? displayName,
  ) async {
    try {
      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/exchange'),
            headers: {'content-type': 'application/json'},
            body: jsonEncode({
              'provider': provider,
              'token': token,
              'age_bracket': ?bracket?.wire,
              'display_name': ?displayName,
            }),
          )
          .timeout(const Duration(seconds: 10));

      if (response.statusCode != 200) {
        _lastError = _messageFrom(response.body) ?? 'Could not sign in.';
        _lastFailure = _codeFrom(response.body) == 'age_bracket_required'
            ? AuthFailure.ageBracketRequired
            : AuthFailure.rejected;
        notifyListeners();
        return false;
      }
      await _adopt(response.body);
      return true;
    } on Object {
      // Timeout, DNS failure, connection refused, TLS failure — from here they
      // are the same thing: nobody answered.
      _lastError = 'Could not reach ChessMate.';
      _lastFailure = AuthFailure.unreachable;
      notifyListeners();
      return false;
    }
  }

  /// Exchanges a stored refresh token for a new session.
  ///
  /// A rejection here is final: the server revokes the whole chain when a token
  /// is reused, so retrying with the same one would only fail again.
  Future<bool> restore() async {
    try {
      final prefs = await SharedPreferences.getInstance();
      final refresh = prefs.getString(_refreshKey);
      if (refresh == null) return false;

      final response = await _http
          .post(
            Uri.parse('$baseUrl/v1/auth/refresh'),
            headers: {'content-type': 'application/json'},
            body: jsonEncode({'refresh_token': refresh}),
          )
          .timeout(const Duration(seconds: 10));

      if (response.statusCode != 200) {
        await prefs.remove(_refreshKey);
        return false;
      }
      await _adopt(response.body);
      return true;
    } on Object {
      return false;
    }
  }

  Future<void> _adopt(String body) async {
    final json = jsonDecode(body) as Map<String, dynamic>;
    _accessToken = json['access_token'] as String;
    _account = Account.fromJson(json['user'] as Map<String, dynamic>);
    _lastError = null;
    _lastFailure = null;
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.setString(_refreshKey, json['refresh_token'] as String);
    } on Object {
      // The session still works for this run.
    }
    notifyListeners();
  }

  static String? _codeFrom(String body) {
    try {
      return (jsonDecode(body) as Map<String, dynamic>)['error'] as String?;
    } on Object {
      return null;
    }
  }

  static String? _messageFrom(String body) {
    try {
      return (jsonDecode(body) as Map<String, dynamic>)['message'] as String?;
    } on Object {
      return null;
    }
  }

  /// Deletes the account on the server, then forgets it here.
  ///
  /// The server erases the account outright — this is not a request for
  /// somebody to consider later — so there is nothing to undo and nothing to
  /// come back to. Local state is only cleared once the server has confirmed;
  /// signing out first would leave an account nobody can reach but which still
  /// exists.
  ///
  /// Returns false and leaves the session alone if the server could not be
  /// reached, so the caller can say so rather than implying it worked.
  Future<bool> deleteAccount() async {
    final token = _accessToken;
    if (token == null) return false;

    try {
      final response = await _http.delete(
        Uri.parse('$baseUrl/v1/me'),
        headers: {'Authorization': 'Bearer $token'},
      );
      // 204 is the delete; 401 means the account is already gone, which is the
      // outcome asked for and not a failure to report.
      if (response.statusCode != 204 && response.statusCode != 401) {
        _lastError = _messageFrom(response.body);
        return false;
      }
    } on Object {
      _lastError = 'Could not reach the server.';
      return false;
    }

    await signOut();
    return true;
  }

  Future<void> signOut() async {
    _accessToken = null;
    _account = null;
    notifyListeners();
    try {
      final prefs = await SharedPreferences.getInstance();
      await prefs.remove(_refreshKey);
    } on Object {
      // Nothing to do.
    }
  }
}
