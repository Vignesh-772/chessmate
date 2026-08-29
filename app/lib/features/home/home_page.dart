import 'package:flutter/material.dart';

import '../../core/auth/auth_client.dart';
import '../../core/config/app_config.dart';
import '../../core/config/config_client.dart';
import '../settings/settings_page.dart';
import '../voice/livekit_transport.dart';
import '../voice/voice_controller.dart';
import 'home_style.dart';
import 'offline_tab.dart';
import 'online_tab.dart';

/// The landing screen: two tabs, because the app is really two products.
///
/// Offline is a single-player game that happens to be chess. Online is a
/// service you have an account and a rating on. Folding them into one scroll
/// put the online half at the bottom of a page about the computer, which is
/// where it stayed unfound.
class HomePage extends StatefulWidget {
  const HomePage({
    super.key,
    this.auth,
    this.apiBaseUrl,
    this.voiceTransport,
    this.initialTab = 0,
    this.config,
  });

  /// Injected in tests; built from the configured API base otherwise.
  final AuthClient? auth;
  final String? apiBaseUrl;
  final VoiceTransport? voiceTransport;

  /// 0 offline, 1 online.
  final int initialTab;

  /// Which features are switched on. Null falls back to everything enabled,
  /// which is what a test and a config outage both look like.
  final ConfigClient? config;

  @override
  State<HomePage> createState() => _HomePageState();
}

class _HomePageState extends State<HomePage>
    with SingleTickerProviderStateMixin {
  static const _defaultApi = String.fromEnvironment(
    'CHESSMATE_API',
    defaultValue: 'http://localhost:8080',
  );

  String get _api => widget.apiBaseUrl ?? _defaultApi;
  late final AuthClient _auth = widget.auth ?? AuthClient(baseUrl: _api);

  /// One transport for the life of the screen. Built lazily and kept, rather
  /// than made in `build`: a new one per rebuild would hand the game page a
  /// different object mid-call and strand the connected room in the old one.
  /// Null when voice is switched off, which is what makes the voice bar say
  /// so plainly rather than offering a button that cannot work.
  late final VoiceTransport? _transport = _flag(Feature.voice)
      ? (widget.voiceTransport ?? LiveKitTransport())
      : null;
  bool _flag(String name) => widget.config?.config.flag(name) ?? true;

  /// The online tab earns its place only if something behind it is on.
  bool get _showOnlineTab =>
      _flag(Feature.online) ||
      _flag(Feature.rooms) ||
      _flag(Feature.tournaments) ||
      _flag(Feature.leaderboard);

  late final TabController _tabs = TabController(
    length: 2,
    vsync: this,
    initialIndex: widget.initialTab,
  );

  @override
  void dispose() {
    _tabs.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Scaffold(
        backgroundColor: ground,
        body: SafeArea(
          child: Column(
            children: [
              _masthead(),
              if (_showOnlineTab) _tabBar(),
              Expanded(
                child: _showOnlineTab
                    ? TabBarView(
                        controller: _tabs,
                        children: [
                          OfflineTab(config: widget.config),
                          OnlineTab(
                            auth: _auth,
                            apiBaseUrl: _api,
                            voiceTransport: _transport,
                            config: widget.config,
                          ),
                        ],
                      )
                    // With every online feature off there is nothing to switch
                    // to, and a tab bar with one tab is a label pretending to
                    // be a control.
                    : OfflineTab(config: widget.config),
              ),
            ],
          ),
        ),
      );

  Widget _masthead() => Padding(
        padding: const EdgeInsets.fromLTRB(24, 10, 12, 0),
        child: Row(
          children: [
            const Expanded(
              child: Text(
                'ChessMate',
                style: TextStyle(
                  color: buff,
                  fontSize: 28,
                  height: 1,
                  fontWeight: FontWeight.w800,
                  letterSpacing: -1.1,
                ),
              ),
            ),
            IconButton(
              tooltip: 'Settings',
              icon: const Icon(Icons.settings_outlined, color: muted),
              onPressed: () => Navigator.of(context).push(
                MaterialPageRoute<void>(builder: (_) => SettingsPage(auth: _auth)),
              ),
            ),
          ],
        ),
      );

  /// Two tabs, sized to their labels rather than stretched across the width.
  ///
  /// A full-width two-tab bar reads as a segmented control, which implies a
  /// setting being toggled rather than two places to be.
  Widget _tabBar() => Align(
        alignment: Alignment.centerLeft,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(14, 2, 14, 2),
          child: TabBar(
            controller: _tabs,
            isScrollable: true,
            tabAlignment: TabAlignment.start,
            labelColor: buff,
            unselectedLabelColor: muted,
            indicatorColor: brass,
            indicatorSize: TabBarIndicatorSize.label,
            indicatorWeight: 2.5,
            dividerColor: Colors.transparent,
            overlayColor: WidgetStatePropertyAll(
              brass.withValues(alpha: 0.06),
            ),
            labelStyle: const TextStyle(
              fontSize: 15,
              fontWeight: FontWeight.w700,
              letterSpacing: 0.2,
            ),
            unselectedLabelStyle: const TextStyle(
              fontSize: 15,
              fontWeight: FontWeight.w600,
            ),
            tabs: const [
              Tab(text: 'Offline'),
              Tab(text: 'Online'),
            ],
          ),
        ),
      );
}
