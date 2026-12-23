//! The webview dictionaries (`src/i18n`) at run time: the native widgets look strings up by the same keys, so a
//! wording change in the TS dictionaries reaches both docks. Each language is parsed once, when first asked for.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::Lang;

/// `"key": "value"` pairs of one TS object literal starting at `start` and ending at the first
/// line that is just `}` / `};` (values keep their TS escapes; see `unescape`).
pub(crate) fn pairs(src: &str, start: &str) -> Vec<(String, String)> {
    let from = src.find(start).unwrap_or_else(|| panic!("{start} not found")) + start.len();
    let body = &src[from..from + src[from..].find("\n}").expect("object end")];
    let mut strings = Vec::new(); // (literal, followed by ':')
    let mut chars = body.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut end = i + 1;
        while let Some((j, c)) = chars.next() {
            end = j;
            if c == '\\' {
                chars.next();
            } else if c == '"' {
                break;
            }
        }
        let colon = body[end + 1..].trim_start().starts_with(':');
        strings.push((body[i + 1..end].to_string(), colon));
    }
    let mut out = Vec::new();
    let mut it = strings.into_iter();
    while let Some((s, colon)) = it.next() {
        if colon {
            out.push((s, it.next().expect("value").0));
        }
    }
    out
}

/// The escapes of a TS string literal: `\"`, `\\`, `\n`, `\t`, `\uXXXX`, `\u{…}`.
pub(crate) fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = if it.peek() == Some(&'{') {
                    it.next();
                    it.by_ref().take_while(|&c| c != '}').collect()
                } else {
                    it.by_ref().take(4).collect()
                };
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

fn source(lang: Lang) -> (&'static str, &'static str) {
    const BASE: &str = include_str!("../../i18n/translations.ts");
    match lang {
        Lang::Fr => (BASE, "const fr: Dictionary = {"),
        Lang::En => (BASE, "const en = {"),
        Lang::Es => (include_str!("../../i18n/locales/es.ts"), "= {"),
        Lang::De => (include_str!("../../i18n/locales/de.ts"), "= {"),
        Lang::Tr => (include_str!("../../i18n/locales/tr.ts"), "= {"),
        Lang::Ar => (include_str!("../../i18n/locales/ar.ts"), "= {"),
        Lang::Ja => (include_str!("../../i18n/locales/ja.ts"), "= {"),
        Lang::Pt => (include_str!("../../i18n/locales/pt.ts"), "= {"),
        Lang::It => (include_str!("../../i18n/locales/it.ts"), "= {"),
        Lang::Ru => (include_str!("../../i18n/locales/ru.ts"), "= {"),
        Lang::Ko => (include_str!("../../i18n/locales/ko.ts"), "= {"),
        Lang::Zh => (include_str!("../../i18n/locales/zh.ts"), "= {"),
        Lang::Nl => (include_str!("../../i18n/locales/nl.ts"), "= {"),
        Lang::Fa => (include_str!("../../i18n/locales/fa.ts"), "= {"),
        Lang::Uk => (include_str!("../../i18n/locales/uk.ts"), "= {"),
        Lang::Pl => (include_str!("../../i18n/locales/pl.ts"), "= {"),
        Lang::He => (include_str!("../../i18n/locales/he.ts"), "= {"),
    }
}

type Dict = HashMap<&'static str, &'static str>;

/// Strings only the native dock has (no WebView page shows them yet): `(key, English, French)`. A webview dictionary
/// that has the key wins; the other languages are in `i18n/native.txt`.
pub const NATIVE: &[(&str, &str, &str)] = &[
    ("settings.appPreviewControls", "Playback buttons in previews", "Boutons de lecture dans les aperçus"),
    ("settings.appPreviewControlsHint", "Previous, play and next under the windows of an app that plays music or a video.", "Précédent, lecture et suivant sous les fenêtres d’une application qui joue de la musique ou une vidéo."),
    ("preview.actionUnavailable", "The app no longer accepts this command", "L'application n'accepte plus cette commande"),
    ("winx.control", "Control Panel", "Panneau de configuration"),
    ("desktops.move", "Move windows between desktops", "Changer une fenêtre de bureau"),
    ("settings.barText", "Bar text color", "Couleur du texte de la barre"),
    ("settings.ambianceCover", "Cover picture behind the bar", "Pochette derrière la barre"),
    ("settings.ambianceCoverHint", "With a solid theme. Off: the bar only takes the colors of the cover.", "Avec un thème uni. Désactivé : la barre prend seulement les couleurs de la pochette."),
    ("frame.zoom", "Zoom", "Zoom"),
    ("frame.moveX", "Left to right", "Gauche à droite"),
    ("frame.moveY", "Top to bottom", "Haut en bas"),
    ("settings.trackToast", "Show a notification when the song changes", "Afficher une notification quand le morceau change"),
    ("menu.pinStart", "Pin to Start menu", "Épingler au menu Démarrer"),
    ("settings.attentionStyle", "Attention effect", "Effet d'attention"),
    ("settings.attentionFlash", "Flash", "Clignotement"),
    ("settings.attentionBounce", "Bounce", "Rebond"),
    ("settings.windowGap", "Window gap", "Espacement des fenêtres"),
    ("settings.windowGapHint", "Space between the dock and maximized windows, from 0 to 48 px.", "Espace entre le dock et les fenêtres agrandies, de 0 à 48 px."),
    ("settings.hideMaximized", "Also hide over maximized windows", "Masquer aussi devant les fenêtres agrandies"),
    ("settings.adaptiveKeepStretched", "Keep adaptive bar stretched", "Garder la barre adaptative étirée"),
    (
        "settings.adaptiveKeepStretchedHint",
        "Stay stretched while any visible maximized window is on the screen, even behind smaller windows",
        "Reste étirée tant qu'une fenêtre agrandie est visible sur l'écran, même derrière une plus petite fenêtre",
    ),
    ("settings.hideIdleMedia", "Hide media widget when idle", "Masquer le widget média à l'arrêt"),
    (
        "settings.hideIdleMediaHint",
        "Collapse the media tile out of the bar when nothing is playing",
        "Retire la tuile média de la barre lorsqu'aucune lecture n'est en cours",
    ),
    ("settings.autoBalanceSearch", "Auto-balance Search bar width", "Équilibrer la largeur de la recherche"),
    (
        "settings.autoBalanceSearchHint",
        "Dynamically resize the Search tile left of the divider so both sides stay symmetrical",
        "Ajuste dynamiquement la largeur de la recherche à gauche du séparateur pour garder les deux côtés symétriques",
    ),
    ("settings.winKeyOpensSearch", "Open Search on Windows key", "Ouvrir la recherche avec la touche Win"),
    (
        "settings.winKeyOpensSearchHint",
        "Pressing the Windows key opens Search when Search is on the bar (clicking the Start icon still opens Start)",
        "La touche Windows ouvre la recherche lorsqu'elle est dans la barre (cliquer sur Démarrer ouvre toujours le menu)",
    ),
    ("menu.runAsAdmin", "Run as administrator", "Exécuter en tant qu'administrateur"),
    ("menu.endTask", "End task", "Fin de tâche"),
    ("menu.copyPath", "Copy as path", "Copier comme chemin"),
    ("menu.properties", "Properties", "Propriétés"),
    ("prayer.jakimZone", "JAKIM zone", "Zone JAKIM"),
    ("prayer.jakimZoneHint", "Official times from JAKIM e-Solat for your zone", "Horaires officiels JAKIM e-Solat de votre zone"),
    ("widget.control-center.name", "Control Center", "Centre de contrôle"),
    ("widget.control-center.desc", "Sound, displays, Wi-Fi, NightShift and power", "Son, écrans, Wi-Fi, NightShift et alimentation"),
    ("widget.pin-add.name", "Pin an app", "Épingler une application"),
    ("widget.pin-add.desc", "Choose an application or shortcut", "Choisir une application ou un raccourci"),
    ("widget.pc-lighting.name", "PC lighting", "Éclairage du PC"),
    ("widget.pc-lighting.desc", "Switch day and night with NightLighting", "Basculer entre jour et nuit avec NightLighting"),
    ("widget.recycle-bin.name", "Recycle Bin", "Corbeille"),
    ("widget.recycle-bin.desc", "Open or empty the Recycle Bin", "Ouvrir ou vider la corbeille"),
    ("widget.wifi.name", "Wi-Fi", "Wi-Fi"),
    ("widget.antigravity.name", "Antigravity", "Antigravity"),
    ("account.signIn.antigravity", "Sign in with Antigravity", "Se connecter avec Antigravity"),
    (
        "account.antigravity.note",
        "Needs the Antigravity CLI (agy 1.5.22 or later). Lucent reads the quota through « agy usage » and never sees your sign-in.",
        "Nécessite la CLI Antigravity (agy 1.5.22 ou plus récent). Lucent lit le quota avec « agy usage » et ne voit jamais votre connexion.",
    ),
    ("widget.antigravity.desc", "Gemini and Claude/GPT 5-hour and weekly quota from the agy CLI", "Quotas 5 heures et hebdomadaires Gemini et Claude/GPT, lus par la CLI agy"),
    ("widget.wifi.desc", "The network in use, its signal, and the network list", "Le réseau utilisé, son signal et la liste des réseaux"),
    ("net.notConnected", "Not connected", "Non connecté"),
    ("net.connectedShort", "Connected", "Connecté"),
    ("settings.thanks", "Thanks to everyone who reported bugs", "Merci à tous ceux qui ont signalé des bugs"),
    ("menu.unpinStart", "Unpin from Start menu", "Détacher du menu Démarrer"),
    ("menu.pinBoth", "Pin to dock and Start menu", "Épingler au dock et au menu Démarrer"),
    ("menu.startPicture", "Image or GIF…", "Image ou GIF…"),
    ("menu.startPictureReset", "Back to the Lucent mark", "Revenir au logo Lucent"),
    ("menu.floatPicture", "Float on screen", "Faire flotter sur l'écran"),
    ("menu.unfloat", "Close floating picture", "Fermer l'image flottante"),
    ("menu.framePicture", "Choose a picture or GIF…", "Choisir une image ou un GIF…"),
    ("menu.floatNew", "Float a picture on screen…", "Faire flotter une image…"),
    ("settings.alwaysOnTop", "Always on top", "Toujours au premier plan"),
    ("settings.desktopOnly", "Only on the desktop", "Seulement sur le bureau"),
    (
        "settings.desktopOnlyHint",
        "The bar shows only while the desktop and your wallpaper are in front. Any open app slides it away; the screen edge brings it back",
        "La barre ne s'affiche que lorsque le bureau est au premier plan, avec votre fond d'écran. Toute application ouverte la masque, le bord de l'écran la rappelle",
    ),
    ("settings.dockExtraHeight", "Extra dock height", "Hauteur supplémentaire du dock"),
    ("settings.gpu", "GPU", "GPU"),
    ("settings.gpuHint", "Which processor draws the bar and its animations. The docks rebuild on it as soon as you pick another one.", "Quel processeur dessine la barre et ses animations. Les docks se reconstruisent dessus dès que vous en choisissez un autre"),
    ("settings.gpuMode", "Processor", "Processeur"),
    ("settings.gpuActive", "In use", "Utilisée"),
    ("settings.gpuAuto", "Automatic", "Automatique"),
    ("settings.gpuIntegrated", "Integrated (iGPU)", "Intégrée (iGPU)"),
    ("settings.gpuDiscrete", "Discrete (dGPU)", "Dédiée (dGPU)"),
    ("settings.barAdaptive", "Adaptive", "Adaptative"),
    (
        "settings.barStyleHintAdaptive",
        "Adaptive: a floating capsule over the desktop that stretches along the whole edge while an app is maximized.",
        "Adaptative : une capsule flottante sur le bureau, qui s'étire sur tout le bord quand une application est agrandie.",
    ),
    ("settings.autoHideStyle", "Hide animation", "Animation de masquage"),
    ("settings.autoHideSlide", "Slide", "Glissement"),
    ("settings.autoHideFade", "Fade", "Fondu"),
    ("settings.autoHideScale", "Modern", "Moderne"),
    ("settings.dragHint", "You can also drag the bar itself up or down: it stays where you drop it, and snaps to the top past the middle of the screen.", "Vous pouvez aussi faire glisser la barre vers le haut ou le bas : elle reste où vous la lâchez, et passe en haut au-delà du milieu de l'écran."),
    ("flyout.wifiNetworks", "Wi-Fi networks", "Réseaux Wi-Fi"),
    ("flyout.bluetoothDevices", "Bluetooth devices", "Appareils Bluetooth"),
    ("flyout.openSettings", "More settings", "Plus de paramètres"),
    ("settings.lyricsGlassBridge", "Glass bridge for lyrics", "Pont de verre pour les paroles"),
    ("settings.lyricsPlacement", "Lyrics position", "Position des paroles"),
    ("settings.lyricsInDock", "Under the song title", "Sous le titre"),
    ("settings.lyricsOutside", "Outside the dock", "À côté du dock"),
    ("settings.lyricsBassLight", "Bass light for lyrics", "Lumière des basses pour les paroles"),
    ("settings.showLyrics", "Show lyrics", "Afficher les paroles"),
    ("settings.showLyricsHint", "The floating player shows the current line of the song. Sends the artist and title to lrclib.net.", "Le lecteur flottant affiche la ligne en cours de la chanson. Envoie l'artiste et le titre à lrclib.net."),
    ("settings.keepOtherScreens", "Keep the bar on the other screens", "Garder la barre sur les autres écrans"),
    ("settings.keepOtherScreensHint", "A game or fullscreen app hides the bar only on its own screen, even while you use another one. Rest the cursor on the screen edge to open it there.", "Un jeu ou une application en plein écran masque la barre seulement sur son écran, même quand vous en utilisez un autre. Laissez le curseur au bord de l'écran pour l'y ouvrir."),
    ("settings.font", "Font", "Police"),
    ("settings.lockWidgets", "Lock widgets", "Verrouiller les widgets"),
    ("settings.unlockWidgets", "Unlock widgets", "Déverrouiller les widgets"),
    ("widget.links.name", "Lucent links", "Liens Lucent"),
    ("widget.desk-widgets.name", "Desktop widgets", "Widgets du bureau"),
    ("widget.desk-widgets.desc", "Large weather, calendar, clock and photo cards on your desktop, under every app", "De grandes cartes météo, calendrier, horloge et photo sur le bureau, sous toutes les apps"),
    ("desk.title", "Desktop widgets", "Widgets du bureau"),
    ("desk.hint", "On your desktop, under every app", "Sur le bureau, sous toutes les apps"),
    ("widget.links.desc", "The Lucent Discord server and GitHub page, one click away", "Le serveur Discord et la page GitHub de Lucent, à un clic"),
    ("settings.dateFormat", "Date", "Date"),
    ("settings.dateFormatHint", "The order of day, month and year on the clock. Automatic follows the language.", "L'ordre du jour, du mois et de l'année sur l'horloge. Automatique suit la langue."),
    ("startbtn.windows", "Use Windows logo", "Utiliser le logo Windows"),
    ("settings.lockBarSize", "Lock the bar size", "Verrouiller la taille de la barre"),
    ("settings.lockBarSizeHint", "Dragging the ends or the edge of the bar no longer resizes it. The size slider still works.", "Tirer les bouts ou le bord de la barre ne la redimensionne plus. Le curseur de taille fonctionne toujours."),
    ("settings.lockWidgetsHint", "Widgets on the bar can no longer be moved, resized or removed by accident.", "Les widgets de la barre ne peuvent plus être déplacés, redimensionnés ou retirés par erreur."),
    ("settings.oldThemes", "Old themes", "Anciens thèmes"),
    ("settings.legacy", "Legacy mode", "Mode Legacy"),
    ("settings.legacyHint", "The original Lucent look: Segoe UI, clear liquid glass, the bulge. Off puts your look back.", "Le look de Lucent d'origine : Segoe UI, verre liquide clair, la bulle. Désactivé, votre look revient."),
    ("settings.oldThemesHint", "The brighter colors and Start button from before Lucent Obsidian.", "Les couleurs plus vives et le bouton Démarrer d'avant Lucent Obsidian."),
    ("settings.dwellReveal", "Come back as soon as the cursor touches the edge", "Revenir dès que le curseur touche le bord"),
    ("settings.music", "Music", "Musique"),
    ("settings.soundWave", "Bubble that beats with the music", "Bulle qui bat avec la musique"),
    ("settings.perMonitorMedia", "Media effects on active monitor only", "Effets média sur l'écran actif uniquement"),
    ("settings.perMonitorMediaHint", "Only pulses the bar and music ambiance on the screen where the media window is.", "N'anime la bulle et l'ambiance musicale que sur l'écran de la fenêtre média."),
    ("settings.adaptiveSplitStretch", "Keep stretched in split-screen", "Rester étirée en écran partagé"),
    ("settings.adaptiveSplitStretchHint", "Keeps the adaptive bar stretched when snapped windows fill the screen.", "Garde la barre adaptative étirée lorsque des fenêtres ancrées remplissent l'écran."),
    ("settings.dynamicNotch", "Dynamic notch", "Encoche dynamique"),
    ("settings.dynamicNotchHint", "A black notch at the top centre of the screen that grows under the cursor. Drag any widget there to put it in the notch.", "Une encoche noire en haut au centre de l'écran, qui s'agrandit sous le curseur. Glissez n'importe quel widget à cet endroit pour le mettre dedans."),
    ("settings.screenshotDock", "Show the bar in screenshots", "Montrer la barre dans les captures d'écran"),
    ("settings.screenshotDockHint", "With Print Screen, Windows+Shift+S and the Snipping Tool. The glass pauses for a few seconds, then goes live again.", "Avec Impr. écran, Windows+Maj+S et l'Outil Capture. Le verre se fige quelques secondes, puis redevient vivant."),
    ("settings.musicBulge", "Bubble strength", "Intensité de la bulle"),
    ("settings.accentControls", "Media buttons in the accent color", "Boutons média en couleur d'accent"),
    ("settings.volumeStep", "Volume step of the mouse wheel", "Pas du volume à la molette"),
    ("settings.gamePerformance", "In-game performance", "Performances en jeu"),
    ("settings.gameMode", "Game mode", "Mode jeu"),
    ("settings.quickToggles", "Quick toggles", "Interrupteurs rapides"),
    ("settings.toggleHotspot", "Mobile hotspot", "Point d'accès mobile"),
    ("settings.toggleFocus", "Focus (Lucent)", "Concentration (Lucent)"),
    ("settings.toggleMic", "Microphone", "Micro"),
    ("settings.toggleSaver", "Energy saver", "Économiseur d'énergie"),
    ("settings.toggleDark", "Windows dark mode", "Mode sombre de Windows"),
    ("battery.saver", "Battery saver", "Économiseur de batterie"),
    ("battery.saverHint", "Applies while the PC runs on battery", "S'applique quand le PC est sur batterie"),
    ("battery.settings", "Power settings", "Paramètres d'énergie"),
    ("picker.categoryOff", "The widgets of this category are turned off in Settings › Modules.", "Les widgets de cette catégorie sont désactivés dans Paramètres › Modules."),
    ("tray.appMenu", "App menu", "Menu de l'application"),
    ("tray.dropPin", "Release to pin", "Relâchez pour épingler"),
    ("tray.dropCancel", "Release to cancel", "Relâchez pour annuler"),
    ("tray.dragToPin", "Drag to the bar to pin", "Glissez vers la barre pour épingler"),
    ("tray.pin", "Keep on the bar", "Garder sur la barre"),
    ("tray.unpin", "Remove from the bar", "Retirer de la barre"),
    ("settings.altTabHover", "Select a window by moving the mouse over it", "Sélectionner une fenêtre au survol de la souris"),
    ("settings.adminKeys", "Work over administrator apps", "Fonctionner par-dessus les applications administrateur"),
    ("settings.adminKeysHint", "Alt+Tab and the Windows key keep opening Lucent while an app run as administrator is in front. Windows asks for permission once: a small helper is added to Program Files.", "Alt+Tab et la touche Windows continuent d'ouvrir Lucent quand une application lancée en administrateur est devant. Windows demande l'autorisation une fois : un petit assistant est ajouté dans Program Files."),
    ("settings.adminKeysFailed", "Permission was not given: nothing was changed", "Autorisation refusée : rien n'a été modifié"),
    ("settings.adminKeysOld", "The key helper is out of date", "L'assistant clavier n'est plus à jour"),
    ("settings.adminKeysUpdate", "Update", "Mettre à jour"),
    ("devices.noLevel", "Doesn't share its battery level", "Ne communique pas sa batterie"),
    ("devices.emptyHint", "No connected device found. Bluetooth devices, Logitech wireless devices and Xbox controllers appear here once they are on.", "Aucun appareil connecté. Les appareils Bluetooth, les périphériques sans fil Logitech et les manettes Xbox apparaissent ici une fois allumés."),
    ("devices.settings", "Bluetooth settings", "Paramètres Bluetooth"),
    ("widget.notifications.name", "Notifications", "Notifications"),
    ("widget.notifications.desc", "Windows' notification center: read, open or clear what apps sent you", "Le centre de notifications de Windows : lire, ouvrir ou effacer ce que les applications ont envoyé"),
    ("notifications.none", "No new notifications", "Aucune nouvelle notification"),
    ("notifications.clearAll", "Clear all", "Tout effacer"),
    ("notifications.off", "Access is off", "Accès désactivé"),
    ("notifications.offHint", "Windows does not let apps read your notifications yet. In Windows settings, turn on notification access for this device, for apps, and for desktop apps. They stay on this PC.", "Windows ne laisse pas encore les applications lire vos notifications. Dans les paramètres Windows, activez l'accès aux notifications pour cet appareil, pour les applications et pour les applications de bureau. Elles restent sur ce PC."),
    ("notifications.allow", "Open Windows settings", "Ouvrir les paramètres Windows"),
    ("settings.taskbarRestore", "Show the Windows taskbar", "Afficher la barre des tâches Windows"),
    ("settings.iconMagnify", "Icons grow on hover", "Les icônes grossissent au survol"),
    ("settings.iconMagnifyInPlace", "Icons stay in their place", "Les icônes restent à leur place"),
    ("settings.iconMagnifyInPlaceHint", "They still grow under the cursor, without pushing their neighbors aside.", "Elles grossissent toujours sous le curseur, sans pousser leurs voisines."),
    ("settings.iconMagnifyHint", "Off: the icons stay in place under the cursor, the bubble effect still follows it.", "Désactivé : les icônes restent en place sous le curseur, l'effet de bulle le suit toujours."),
    ("settings.dimMinimized", "Dim minimized apps", "Atténuer les applications réduites"),
    ("settings.dimMinimizedHint", "An app whose windows are all minimized shows a fainter icon.", "Une application dont toutes les fenêtres sont réduites affiche une icône plus pâle."),
    ("settings.minimizedOpacity", "Visibility of minimized apps", "Visibilité des applications réduites"),
    ("widget.folder.name", "App Folder", "Dossier d'applications"),
    ("widget.folder.desc", "Group apps in one tile, with your own picture or GIF", "Regroupe des apps dans une tuile, avec votre image ou GIF"),
    ("settings.launcher", "Launcher", "Lanceur"),
    ("settings.keywordsPlaceholder", "renewal, subscription", "renouvellement, abonnement"),
    ("widget.ai-chat.name", "AI Chat", "Chat IA"),
    ("widget.ai-chat.desc", "Talk to Claude or Antigravity with your own sign-in, and switch AI mid-conversation", "Discutez avec Claude ou Antigravity avec votre compte, et changez d'IA en pleine conversation"),
    ("chat.ask", "Ask an AI", "Demander à une IA"),
    ("chat.you", "You", "Vous"),
    ("chat.new", "New chat", "Nouvelle discussion"),
    ("chat.message", "Message {ai}…", "Message à {ai}…"),
    ("chat.answering", "{ai} is answering…", "{ai} répond…"),
    ("chat.empty", "Ask anything. You can switch AI between messages: it sees the whole conversation.", "Posez votre question. Vous pouvez changer d'IA entre deux messages : elle voit toute la conversation."),
    ("modules.allOn", "Turn all on", "Tout activer"),
    ("chat.none", "Sign in to an AI or download a model in Settings › AI Chat, then open this panel again.", "Connectez une IA ou téléchargez un modèle dans Paramètres › Chat IA, puis rouvrez ce panneau."),
    ("settings.tab.aiChat", "AI Chat", "Chat IA"),
    ("aichat.cloud", "Online AIs", "IA en ligne"),
    ("aichat.cloudDesc", "Every AI that is ready can answer in AI Chat, best first.", "Chaque IA prête peut répondre dans le Chat IA, la meilleure en premier."),
    ("chat.ranked", "Best to worst · LMArena text score, {date}", "Du meilleur au moins bon · score texte LMArena, {date}"),
    ("chat.onPc", "On this PC", "Sur ce PC"),
    ("chat.setUp", "Click to connect", "Cliquer pour connecter"),
    ("chat.keyGemini", "Free key from Google AI Studio: get it, then paste it here.", "Clé gratuite de Google AI Studio : récupérez-la, puis collez-la ici."),
    ("chat.keyOpenRouter", "One free OpenRouter key adds GLM, Gemma and Nemotron: get it, then paste it here.", "Une seule clé OpenRouter gratuite ajoute GLM, Gemma et Nemotron : récupérez-la, puis collez-la ici."),
    ("chat.keyDeepSeek", "DeepSeek is no longer free: it needs a DeepSeek API key (paid). Paste it here.", "DeepSeek n'est plus gratuit : il faut une clé API DeepSeek (payante). Collez-la ici."),
    ("chat.cliSignIn", "Signs in with your own {ai} account, in its official app.", "Connexion avec votre propre compte {ai}, dans son application officielle."),
    ("aichat.ranked", "Ranked best to worst by LMArena text score ({date}).", "Classées de la meilleure à la moins bonne selon le score texte LMArena ({date})."),
    ("aichat.ready", "Ready", "Prête"),
    ("aichat.notReady", "Not connected", "Non connectée"),
    ("aichat.viaCli", "signs in through its official app", "connexion par son app officielle"),
    ("aichat.viaGemini", "free Google AI Studio key", "clé Google AI Studio gratuite"),
    ("aichat.viaOpenRouter", "free OpenRouter key", "clé OpenRouter gratuite"),
    ("aichat.getKey", "Get a free key", "Obtenir une clé gratuite"),
    ("aichat.keys", "Free keys", "Clés gratuites"),
    ("local.title", "Models on this PC", "Modèles sur ce PC"),
    ("local.desc", "Runs through Ollama, a free app. Once a model is downloaded, its answers never leave your PC.", "Fonctionne avec Ollama, une app gratuite. Une fois un modèle téléchargé, ses réponses ne quittent jamais votre PC."),
    ("local.checking", "Looking for Ollama…", "Recherche d'Ollama…"),
    ("local.notInstalled", "Ollama is not installed", "Ollama n'est pas installé"),
    ("local.install", "Install Ollama", "Installer Ollama"),
    ("local.installSize", "about 2 GB to download, 3.7 GB installed", "environ 2 Go à télécharger, 3,7 Go une fois installé"),
    ("local.canRun", "What this PC can run", "Ce que ce PC peut faire tourner"),
    ("local.pc", "This PC: {gpu} · RAM {ram}", "Ce PC : {gpu} · RAM {ram}"),
    ("local.noGpu", "no graphics card used", "aucune carte graphique utilisée"),
    ("local.legend", "Speeds estimated from this PC's memory. Green runs well, orange is slow, red will not run well.", "Vitesses estimées d'après la mémoire de ce PC. Vert tourne bien, orange est lent, rouge tournera mal."),
    ("local.fast", "Runs well · {n} tokens/s", "Tourne bien · {n} jetons/s"),
    ("local.slow", "Slow · {n} tokens/s", "Lent · {n} jetons/s"),
    ("local.tooSlow", "Too slow · {n} tokens/s", "Trop lent · {n} jetons/s"),
    ("local.tooBig", "Too big for this PC", "Trop gros pour ce PC"),
    ("local.installer", "Finish the install in Ollama's window", "Terminez l'installation dans la fenêtre d'Ollama"),
    ("local.stopped", "Ollama is installed but not running", "Ollama est installé mais arrêté"),
    ("local.start", "Start Ollama", "Démarrer Ollama"),
    ("local.running", "Ollama is running", "Ollama est lancé"),
    ("local.installed", "On this PC", "Sur ce PC"),
    ("local.suggested", "Download a model", "Télécharger un modèle"),
    ("local.download", "Download", "Télécharger"),
    ("local.remove", "Remove", "Supprimer"),
    ("local.confirmRemove", "Click to confirm", "Cliquez pour confirmer"),
    ("local.custom", "Other model, e.g. llama3.1:8b", "Autre modèle, ex. llama3.1:8b"),
    ("local.downloading", "Downloading {what}…", "Téléchargement de {what}…"),
    ("local.failed", "{what} failed", "Échec : {what}"),
    ("local.note.tiny", "fastest, simple answers", "le plus rapide, réponses simples"),
    ("local.note.small", "quick everyday answers", "réponses rapides au quotidien"),
    ("local.note.allround", "good all-rounder", "polyvalent"),
    ("local.note.medium", "better answers, 8 GB of RAM", "meilleures réponses, 8 Go de RAM"),
    ("local.note.reason", "thinks before answering", "réfléchit avant de répondre"),
    ("local.note.large", "best answers, 16 GB of RAM", "meilleures réponses, 16 Go de RAM"),
    ("account.gemini.chatKey", "Free API key for AI Chat (aistudio.google.com)", "Clé API gratuite pour le Chat IA (aistudio.google.com)"),
    ("account.deepseek.openrouter", "Free OpenRouter key for AI Chat (openrouter.ai)", "Clé OpenRouter gratuite pour le Chat IA (openrouter.ai)"),
    ("settings.dayNight", "Day and night themes", "Thèmes jour et nuit"),
    ("settings.dayNightHint", "Switch between two themes on their own, with Windows' light and dark mode or at sunrise and sunset in your weather city.", "Passe tout seul d'un thème à l'autre, avec le mode clair ou sombre de Windows ou au lever et au coucher du soleil de votre ville météo."),
    ("settings.dayNightOff", "Off", "Désactivé"),
    ("settings.dayNightWindows", "Windows mode", "Mode de Windows"),
    ("settings.dayNightSun", "Sunrise and sunset", "Lever et coucher du soleil"),
    ("settings.dayTheme", "Day theme", "Thème de jour"),
    ("settings.nightTheme", "Night theme", "Thème de nuit"),
    ("settings.accentWindows", "Windows accent color", "Couleur d'accentuation de Windows"),
    ("settings.accentWindowsHint", "The accent follows the one set in Windows, even when Windows takes it from your wallpaper.", "L'accent suit celui de Windows, même quand Windows le prend dans votre fond d'écran."),
    ("setup.dayNight.hint", "Changes theme with Windows' light and dark mode. Pick the day and night themes in Settings › Liquid Glass.", "Change de thème avec le mode clair ou sombre de Windows. Choisissez les thèmes de jour et de nuit dans Paramètres › Verre liquide."),
    ("setup.ready.title", "You're all set", "Tout est prêt"),
    ("setup.ready.subtitle", "Six things worth knowing before you start.", "Six choses utiles à savoir avant de commencer."),
    ("setup.tip.restore", "Gives the Windows taskbar back at any time.", "Rend la barre des tâches de Windows à tout moment."),
    ("setup.tip.pinTitle", "Pin by dragging", "Épinglez en glissant"),
    ("setup.tip.pin", "Drag a shortcut, a program or a folder from the desktop or Explorer onto the bar.", "Glissez un raccourci, un programme ou un dossier du bureau ou de l'Explorateur sur la barre."),
    ("setup.tip.volumeTitle", "Volume with the wheel", "Le volume à la molette"),
    ("setup.tip.volume", "Scroll over an app's icon or over the music to change that app's volume only.", "Tournez la molette sur l'icône d'une app ou sur la musique pour changer le volume de cette app seulement."),
    ("setup.tip.menuTitle", "Right-click the bar", "Clic droit sur la barre"),
    ("setup.tip.menu", "Add widgets, open Settings or undo your last change.", "Ajoutez des widgets, ouvrez les Paramètres ou annulez la dernière modification."),
    ("setup.tip.toolsTitle", "Windows tools", "Outils de Windows"),
    ("setup.tip.tools", "Right-click the Start button for Terminal, Device Manager, Control Panel and the other Windows tools.", "Clic droit sur le bouton Démarrer pour le Terminal, le Gestionnaire de périphériques, le Panneau de configuration et les autres outils de Windows."),
    ("setup.tip.modulesTitle", "More widgets", "Plus de widgets"),
    ("setup.tip.modules", "Settings › Modules turns each widget on or off. A widget turned off leaves the bar and the widget list.", "Paramètres › Modules active ou désactive chaque widget. Un widget désactivé quitte la barre et la liste des widgets."),
];

/// Values are leaked: a dictionary lives for the whole process (one per language used, about 100 KB).
fn dictionary(lang: Lang) -> &'static Dict {
    static DICTS: [OnceLock<Dict>; 17] = [const { OnceLock::new() }; 17];
    DICTS[lang as usize].get_or_init(|| {
        let (src, start) = source(lang);
        let mut d: Dict = pairs(src, start).into_iter().map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(unescape(&v).into_boxed_str()))).collect();
        for &(k, en, fr) in NATIVE {
            match lang {
                Lang::Fr => d.entry(k).or_insert(fr),
                Lang::En => d.entry(k).or_insert(en),
                _ => d.entry(k).or_insert_with(|| bi(lang, fr, en)),
            };
        }
        d
    })
}

/// A native string written in the code in French and English, in `lang`: `i18n/native.txt` has the other languages, one
/// line per English text (English while a line is missing).
pub fn bi(lang: Lang, fr: &'static str, en: &'static str) -> &'static str {
    static TABLE: OnceLock<HashMap<&str, Vec<&str>>> = OnceLock::new();
    const COLUMNS: [Lang; 15] = [Lang::Es, Lang::De, Lang::Tr, Lang::Ar, Lang::Ja, Lang::Pt, Lang::It, Lang::Ru, Lang::Ko, Lang::Zh, Lang::Nl, Lang::Fa, Lang::Uk, Lang::Pl, Lang::He];
    let Some(col) = COLUMNS.iter().position(|&l| l == lang) else { return if lang == Lang::Fr { fr } else { en } };
    let table = TABLE.get_or_init(|| NATIVE_TABLE.lines().skip(1).map(|l| l.split('|')).filter_map(|mut f| Some((f.next()?, f.collect()))).collect());
    table.get(en).and_then(|row| row.get(col)).copied().unwrap_or(en)
}

const NATIVE_TABLE: &str = include_str!("../../i18n/native.txt");

/// The webview string `key` in `lang`; English when it is missing there, the key itself when nowhere.
pub fn ui(lang: Lang, key: &'static str) -> &'static str {
    dictionary(lang).get(key).or_else(|| dictionary(Lang::En).get(key)).copied().unwrap_or(key)
}

/// A key built at run time (`td` in the WebView: `tier.${key}`): None when no dictionary has it.
pub fn ui_dyn(lang: Lang, key: &str) -> Option<&'static str> {
    dictionary(lang).get(key).or_else(|| dictionary(Lang::En).get(key)).copied()
}

/// `ui` with its `{name}` placeholders filled.
pub fn ui_fill(lang: Lang, key: &'static str, args: &[(&str, &str)]) -> String {
    let mut s = ui(lang, key).to_string();
    for (name, value) in args {
        s = s.replace(&format!("{{{name}}}"), value);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_strings_are_in_every_language() {
        let braces = |s: &str| s.matches('{').count();
        let mut seen = std::collections::HashSet::new();
        for line in NATIVE_TABLE.lines() {
            let row: Vec<&str> = line.split('|').collect();
            assert!(row.len() == 16 && row.iter().all(|c| !c.trim().is_empty() && braces(c) == braces(row[0])), "{line}");
            assert!(seen.insert(row[0]), "twice: {}", row[0]);
        }
        for (key, en, _) in NATIVE {
            assert!(seen.contains(en), "{key} is not in native.txt");
        }
        assert_eq!((bi(Lang::De, "Musique", "Music"), bi(Lang::Nl, "Musique", "Music"), bi(Lang::Fr, "Musique", "Music")), ("Musik", "Muziek", "Musique"));
    }

    #[test]
    fn runtime_lookup_reads_the_webview_dictionaries() {
        assert_eq!(ui(Lang::En, "volume.title"), "Volume");
        assert_eq!(ui(Lang::Fr, "volume.mute"), "Couper le son");
        assert!(!ui(Lang::Ar, "volume.output").is_ascii());
        assert_eq!(ui(Lang::En, "no.such.key"), "no.such.key");
        assert_eq!(unescape(r#"a\"b\\cé\u{1F600}\n"#), "a\"b\\cé😀\n");
        let filled = ui_fill(Lang::En, "storage.freeOf", &[("free", "12 GB"), ("total", "1 TB")]);
        assert!(filled.contains("12 GB") && filled.contains("1 TB") && !filled.contains('{'), "{filled}");
    }
}
