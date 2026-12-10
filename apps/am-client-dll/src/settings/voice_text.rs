//! The Voice tab's words in the game's languages (our own translations).
//!
//! The title names its language by the joaat hash of the language code
//! ("pl", "en-us", ...); [`for_language`] picks the words for it, English
//! when we have none.

/// Every text on the Voice tab.
pub struct Texts {
    pub tab: &'static str,
    pub chat: &'static str,
    pub devices: &'static str,
    pub mode: &'static str,
    /// Push to talk, open mic, off.
    pub modes: [&'static str; 3],
    pub mode_about: &'static str,
    pub level: &'static str,
    pub level_about: &'static str,
    pub volume: &'static str,
    pub volume_about: &'static str,
    pub mic_volume: &'static str,
    pub mic_volume_about: &'static str,
    pub input: &'static str,
    pub input_about: &'static str,
    pub output: &'static str,
    pub output_about: &'static str,
    pub meter: &'static str,
    pub meter_about: &'static str,
    /// The device Windows picks.
    pub default: &'static str,
}

pub const EN: Texts = Texts {
    tab: "Voice",
    chat: "Voice chat",
    devices: "Devices",
    mode: "Talk with",
    modes: ["Push to talk", "Open mic", "Off"],
    mode_about: "Push to talk sends your voice while its key is held (N by default). Open mic sends whenever the microphone hears you. Off sends nothing and plays nobody.",
    level: "Open mic sensitivity",
    level_about: "How loud you must be for open mic to send. Lower hears quieter voices, and more of the room.",
    volume: "Voice volume",
    volume_about: "How loud the other players are.",
    mic_volume: "Microphone volume",
    mic_volume_about: "How loud you are to the others.",
    input: "Microphone",
    input_about: "The microphone voice chat uses. Default follows Windows.",
    output: "Headphones / speakers",
    output_about: "Where the other players are heard. Default follows Windows.",
    meter: "Microphone test",
    meter_about: "What your microphone hears now. Speak: the bar moves when it hears you.",
    default: "Default",
};

const PL: Texts = Texts {
    tab: "Głos",
    chat: "Czat głosowy",
    devices: "Urządzenia",
    mode: "Mówienie",
    modes: ["Naciśnij, by mówić", "Otwarty mikrofon", "Wyłączone"],
    mode_about: "Naciśnij, by mówić: głos idzie, gdy trzymasz klawisz (domyślnie N). Otwarty mikrofon: głos idzie zawsze, gdy mikrofon cię słyszy. Wyłączone: nic nie jest wysyłane ani odtwarzane.",
    level: "Czułość otwartego mikrofonu",
    level_about: "Jak głośno musisz mówić, by otwarty mikrofon wysyłał głos. Niżej: słyszy cichsze głosy, ale też więcej otoczenia.",
    volume: "Głośność głosów",
    volume_about: "Jak głośno słychać innych graczy.",
    mic_volume: "Głośność mikrofonu",
    mic_volume_about: "Jak głośno słyszą cię inni.",
    input: "Mikrofon",
    input_about: "Mikrofon czatu głosowego. Domyślny: ten wybrany w Windows.",
    output: "Słuchawki / głośniki",
    output_about: "Gdzie słychać innych graczy. Domyślne: te wybrane w Windows.",
    meter: "Test mikrofonu",
    meter_about: "Co mikrofon słyszy teraz. Powiedz coś: pasek rusza się, gdy cię słyszy.",
    default: "Domyślne",
};

const DE: Texts = Texts {
    tab: "Stimme",
    chat: "Voice-Chat",
    devices: "Geräte",
    mode: "Sprechen mit",
    modes: ["Push-to-Talk", "Offenes Mikrofon", "Aus"],
    mode_about: "Push-to-Talk sendet deine Stimme, solange die Taste gedrückt ist (standardmäßig N). Offenes Mikrofon sendet, sobald das Mikrofon dich hört. Aus sendet nichts und spielt niemanden ab.",
    level: "Empfindlichkeit offenes Mikro",
    level_about: "Wie laut du sein musst, damit das offene Mikrofon sendet. Niedriger hört leisere Stimmen und mehr vom Raum.",
    volume: "Lautstärke Stimmen",
    volume_about: "Wie laut die anderen Spieler sind.",
    mic_volume: "Mikrofonlautstärke",
    mic_volume_about: "Wie laut du für die anderen bist.",
    input: "Mikrofon",
    input_about: "Das Mikrofon für den Voice-Chat. Standard folgt Windows.",
    output: "Kopfhörer / Lautsprecher",
    output_about: "Wo die anderen Spieler zu hören sind. Standard folgt Windows.",
    meter: "Mikrofontest",
    meter_about: "Was dein Mikrofon gerade hört. Sprich: Der Balken bewegt sich, wenn es dich hört.",
    default: "Standard",
};

const FR: Texts = Texts {
    tab: "Voix",
    chat: "Chat vocal",
    devices: "Périphériques",
    mode: "Parler avec",
    modes: ["Appuyer pour parler", "Micro ouvert", "Désactivé"],
    mode_about: "Appuyer pour parler envoie votre voix tant que la touche est maintenue (N par défaut). Micro ouvert envoie dès que le micro vous entend. Désactivé n'envoie rien et ne fait entendre personne.",
    level: "Sensibilité du micro ouvert",
    level_about: "Le volume qu'il faut pour que le micro ouvert envoie. Plus bas capte des voix plus faibles, et plus de bruit ambiant.",
    volume: "Volume des voix",
    volume_about: "Le volume des autres joueurs.",
    mic_volume: "Volume du micro",
    mic_volume_about: "Votre volume pour les autres.",
    input: "Micro",
    input_about: "Le micro du chat vocal. Par défaut suit Windows.",
    output: "Casque / haut-parleurs",
    output_about: "Où l'on entend les autres joueurs. Par défaut suit Windows.",
    meter: "Test du micro",
    meter_about: "Ce que votre micro entend maintenant. Parlez : la barre bouge quand il vous entend.",
    default: "Par défaut",
};

const IT: Texts = Texts {
    tab: "Voce",
    chat: "Chat vocale",
    devices: "Dispositivi",
    mode: "Parla con",
    modes: ["Premi per parlare", "Microfono aperto", "Disattivato"],
    mode_about: "Premi per parlare invia la tua voce mentre tieni premuto il tasto (N di default). Microfono aperto invia quando il microfono ti sente. Disattivato non invia nulla e non riproduce nessuno.",
    level: "Sensibilità microfono aperto",
    level_about: "Quanto forte devi parlare perché il microfono aperto invii. Più basso sente voci più deboli, e più rumore ambientale.",
    volume: "Volume voci",
    volume_about: "Quanto forte senti gli altri giocatori.",
    mic_volume: "Volume microfono",
    mic_volume_about: "Quanto forte ti sentono gli altri.",
    input: "Microfono",
    input_about: "Il microfono della chat vocale. Predefinito segue Windows.",
    output: "Cuffie / altoparlanti",
    output_about: "Dove senti gli altri giocatori. Predefinito segue Windows.",
    meter: "Test microfono",
    meter_about: "Cosa sente ora il microfono. Parla: la barra si muove quando ti sente.",
    default: "Predefinito",
};

const ES: Texts = Texts {
    tab: "Voz",
    chat: "Chat de voz",
    devices: "Dispositivos",
    mode: "Hablar con",
    modes: ["Pulsar para hablar", "Micrófono abierto", "Desactivado"],
    mode_about: "Pulsar para hablar envía tu voz mientras mantienes la tecla (N por defecto). Micrófono abierto envía siempre que el micrófono te oye. Desactivado no envía nada ni reproduce a nadie.",
    level: "Sensibilidad micrófono abierto",
    level_about: "Lo alto que debes hablar para que el micrófono abierto envíe. Más bajo capta voces más suaves, y más ruido de la sala.",
    volume: "Volumen de voces",
    volume_about: "Lo alto que se oye a los demás jugadores.",
    mic_volume: "Volumen del micrófono",
    mic_volume_about: "Lo alto que te oyen los demás.",
    input: "Micrófono",
    input_about: "El micrófono del chat de voz. Predeterminado sigue a Windows.",
    output: "Auriculares / altavoces",
    output_about: "Dónde se oye a los demás jugadores. Predeterminado sigue a Windows.",
    meter: "Prueba de micrófono",
    meter_about: "Lo que oye tu micrófono ahora. Habla: la barra se mueve cuando te oye.",
    default: "Predeterminado",
};

const PT: Texts = Texts {
    tab: "Voz",
    chat: "Chat de voz",
    devices: "Dispositivos",
    mode: "Falar com",
    modes: ["Apertar para falar", "Microfone aberto", "Desligado"],
    mode_about: "Apertar para falar envia sua voz enquanto a tecla está pressionada (N por padrão). Microfone aberto envia sempre que o microfone ouve você. Desligado não envia nada e não reproduz ninguém.",
    level: "Sensibilidade microfone aberto",
    level_about: "O quão alto você precisa falar para o microfone aberto enviar. Mais baixo capta vozes mais baixas, e mais som do ambiente.",
    volume: "Volume das vozes",
    volume_about: "O volume dos outros jogadores.",
    mic_volume: "Volume do microfone",
    mic_volume_about: "O seu volume para os outros.",
    input: "Microfone",
    input_about: "O microfone do chat de voz. Padrão segue o Windows.",
    output: "Fones / alto-falantes",
    output_about: "Onde os outros jogadores são ouvidos. Padrão segue o Windows.",
    meter: "Teste do microfone",
    meter_about: "O que o microfone ouve agora. Fale: a barra se move quando ele ouve você.",
    default: "Padrão",
};

const RU: Texts = Texts {
    tab: "Голос",
    chat: "Голосовой чат",
    devices: "Устройства",
    mode: "Режим речи",
    modes: ["Нажми и говори", "Открытый микрофон", "Выключен"],
    mode_about: "«Нажми и говори» передаёт голос, пока клавиша зажата (по умолчанию N). «Открытый микрофон» передаёт, когда микрофон вас слышит. «Выключен» ничего не передаёт и никого не воспроизводит.",
    level: "Чувствительность микрофона",
    level_about: "Насколько громко нужно говорить, чтобы открытый микрофон передавал. Ниже — слышит тихие голоса и больше шума вокруг.",
    volume: "Громкость голосов",
    volume_about: "Насколько громко слышно других игроков.",
    mic_volume: "Громкость микрофона",
    mic_volume_about: "Насколько громко вас слышат другие.",
    input: "Микрофон",
    input_about: "Микрофон голосового чата. «По умолчанию» — как в Windows.",
    output: "Наушники / динамики",
    output_about: "Где слышно других игроков. «По умолчанию» — как в Windows.",
    meter: "Проверка микрофона",
    meter_about: "Что микрофон слышит сейчас. Скажите что-нибудь: полоска двигается, когда он вас слышит.",
    default: "По умолчанию",
};

const JA: Texts = Texts {
    tab: "ボイス",
    chat: "ボイスチャット",
    devices: "デバイス",
    mode: "発話方法",
    modes: ["プッシュトゥトーク", "オープンマイク", "オフ"],
    mode_about: "プッシュトゥトーク：キーを押している間だけ声を送信します（初期設定はN）。オープンマイク：マイクが声を拾うと送信します。オフ：何も送信せず、誰の声も再生しません。",
    level: "オープンマイクの感度",
    level_about: "オープンマイクが送信を始める声の大きさ。低いほど小さな声も拾いますが、周囲の音も拾います。",
    volume: "ボイス音量",
    volume_about: "他のプレイヤーの声の大きさ。",
    mic_volume: "マイク音量",
    mic_volume_about: "他のプレイヤーに聞こえるあなたの声の大きさ。",
    input: "マイク",
    input_about: "ボイスチャットで使うマイク。「デフォルト」はWindowsの設定に従います。",
    output: "ヘッドホン／スピーカー",
    output_about: "他のプレイヤーの声を再生する場所。「デフォルト」はWindowsの設定に従います。",
    meter: "マイクテスト",
    meter_about: "マイクが今拾っている音。話しかけると、声に合わせてバーが動きます。",
    default: "デフォルト",
};

const KO: Texts = Texts {
    tab: "음성",
    chat: "음성 채팅",
    devices: "장치",
    mode: "말하기 방식",
    modes: ["눌러서 말하기", "오픈 마이크", "끄기"],
    mode_about: "눌러서 말하기: 키를 누르고 있는 동안 음성을 보냅니다(기본값 N). 오픈 마이크: 마이크에 목소리가 들리면 보냅니다. 끄기: 아무것도 보내거나 재생하지 않습니다.",
    level: "오픈 마이크 감도",
    level_about: "오픈 마이크가 음성을 보내는 데 필요한 목소리 크기입니다. 낮을수록 작은 목소리와 주변 소리도 더 잡습니다.",
    volume: "음성 볼륨",
    volume_about: "다른 플레이어의 목소리 크기입니다.",
    mic_volume: "마이크 볼륨",
    mic_volume_about: "다른 플레이어에게 들리는 내 목소리 크기입니다.",
    input: "마이크",
    input_about: "음성 채팅에 사용할 마이크입니다. 기본값은 Windows 설정을 따릅니다.",
    output: "헤드폰 / 스피커",
    output_about: "다른 플레이어의 목소리가 나오는 곳입니다. 기본값은 Windows 설정을 따릅니다.",
    meter: "마이크 테스트",
    meter_about: "지금 마이크에 들리는 소리입니다. 말해 보세요. 소리가 들리면 막대가 움직입니다.",
    default: "기본값",
};

const ZH_HANS: Texts = Texts {
    tab: "语音",
    chat: "语音聊天",
    devices: "设备",
    mode: "说话方式",
    modes: ["按键说话", "开放麦克风", "关闭"],
    mode_about: "按键说话：按住按键时发送语音（默认为 N）。开放麦克风：麦克风听到你的声音时发送。关闭：不发送也不播放任何语音。",
    level: "开放麦克风灵敏度",
    level_about: "开放麦克风发送语音所需的音量。越低越能收到轻声，也会收进更多环境声。",
    volume: "语音音量",
    volume_about: "其他玩家的声音大小。",
    mic_volume: "麦克风音量",
    mic_volume_about: "其他玩家听到你的声音大小。",
    input: "麦克风",
    input_about: "语音聊天使用的麦克风。“默认”跟随 Windows 设置。",
    output: "耳机 / 扬声器",
    output_about: "播放其他玩家声音的设备。“默认”跟随 Windows 设置。",
    meter: "麦克风测试",
    meter_about: "麦克风当前听到的声音。说话时，长条会随之移动。",
    default: "默认",
};

const ZH_HANT: Texts = Texts {
    tab: "語音",
    chat: "語音聊天",
    devices: "裝置",
    mode: "說話方式",
    modes: ["按鍵說話", "開放麥克風", "關閉"],
    mode_about: "按鍵說話：按住按鍵時傳送語音（預設為 N）。開放麥克風：麥克風聽到你的聲音時傳送。關閉：不傳送也不播放任何語音。",
    level: "開放麥克風靈敏度",
    level_about: "開放麥克風傳送語音所需的音量。越低越能收到輕聲，也會收進更多環境聲。",
    volume: "語音音量",
    volume_about: "其他玩家的聲音大小。",
    mic_volume: "麥克風音量",
    mic_volume_about: "其他玩家聽到你的聲音大小。",
    input: "麥克風",
    input_about: "語音聊天使用的麥克風。「預設」跟隨 Windows 設定。",
    output: "耳機 / 喇叭",
    output_about: "播放其他玩家聲音的裝置。「預設」跟隨 Windows 設定。",
    meter: "麥克風測試",
    meter_about: "麥克風目前聽到的聲音。說話時，長條會隨之移動。",
    default: "預設",
};

/// The language codes each translation is for.
const LANGUAGES: [(&[&str], &Texts); 12] = [
    (&["en", "en-us", "en-gb"], &EN),
    (&["pl", "pl-pl"], &PL),
    (&["de", "de-de"], &DE),
    (&["fr", "fr-fr"], &FR),
    (&["it", "it-it"], &IT),
    (&["es", "es-es", "es-mx", "es-419"], &ES),
    (&["pt", "pt-br", "pt-pt"], &PT),
    (&["ru", "ru-ru"], &RU),
    (&["ja", "ja-jp"], &JA),
    (&["ko", "ko-kr"], &KO),
    (&["zh", "zh-cn", "zh-hans", "zh-chs"], &ZH_HANS),
    (&["zh-tw", "zh-hk", "zh-hant", "zh-cht"], &ZH_HANT),
];

/// The words for the title's language `id` (joaat of its code), English
/// for a language we have no words for.
pub fn for_language(id: u32) -> &'static Texts {
    LANGUAGES
        .iter()
        .find(|(codes, _)| codes.iter().any(|c| am_protocol::joaat(c) == id))
        .map_or(&EN, |(_, t)| t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_titles_language_picks_the_words() {
        assert_eq!(
            for_language(0x0ffe_1db5).tab,
            "Głos",
            "pl as the title names it"
        );
        assert_eq!(for_language(am_protocol::joaat("es-mx")).tab, "Voz");
        assert_eq!(for_language(am_protocol::joaat("zh-tw")).tab, "語音");
        assert_eq!(for_language(0).tab, "Voice");
        assert_eq!(for_language(am_protocol::joaat("xx")).tab, "Voice");
    }

    #[test]
    fn every_language_names_everything() {
        for (codes, t) in LANGUAGES {
            let all = [
                t.tab,
                t.chat,
                t.devices,
                t.mode,
                t.modes[0],
                t.modes[1],
                t.modes[2],
                t.mode_about,
                t.level,
                t.level_about,
                t.volume,
                t.volume_about,
                t.mic_volume,
                t.mic_volume_about,
                t.input,
                t.input_about,
                t.output,
                t.output_about,
                t.meter,
                t.meter_about,
                t.default,
            ];
            assert!(all.iter().all(|s| !s.trim().is_empty()), "{codes:?}");
            // A row's label fits beside its value.
            for label in [
                t.mode,
                t.level,
                t.volume,
                t.mic_volume,
                t.input,
                t.output,
                t.meter,
            ] {
                assert!(label.chars().count() <= 30, "{codes:?}: {label}");
            }
        }
    }
}
