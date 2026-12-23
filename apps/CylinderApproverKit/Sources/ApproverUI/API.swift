// What the two apps use of ApproverUI. The views are built on the protocols of ApproverCore, run on
// `FixtureSession` as well as on the real session, and hold no state that decides anything.
//
//   iPhone   PhoneView(deck, navigation, scanner)             the whole app: the deck and the pages over it
//   Mac      PanelView(inbox, …)                              the whole app: the list, one request at a time, pages
//            MenuBarLabel(state)                              the menu bar item
//            SettingsView(session) { … }                      the Settings scene
//   both     `Deck` and `Inbox` are both `Answering`: what becomes of an answer
//
// An agent's words stand in `Speech` and nowhere else, its names in quotation marks.
