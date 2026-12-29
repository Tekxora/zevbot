//! Helpers for Gemini Live voice calls:
//! 1. Soft, warm marimba-like repeating working chime (24 kHz PCM16 LE).
//! 2. Natural Roman Urdu caption transliteration (zero Devanagari / Urdu-Arabic leakage).

use serde_json::json;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

const GEMINI_REST_BASE: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const TRANSLIT_MODELS: &[&str] = &[
    "gemini-2.5-flash-lite",
    "gemini-2.0-flash-lite",
    "gemini-2.5-flash",
];

/// Returns true if `c` is in Devanagari (Hindi) or Arabic/Urdu script ranges.
pub fn is_indic_or_arabic_char(c: char) -> bool {
    matches!(
        c,
        '\u{0900}'..='\u{097F}'   // Devanagari
        | '\u{A8E0}'..='\u{A8FF}' // Devanagari Extended
        | '\u{0600}'..='\u{06FF}' // Arabic / Urdu
        | '\u{0750}'..='\u{077F}' // Arabic Supplement
        | '\u{08A0}'..='\u{08FF}' // Arabic Extended-A
        | '\u{FB50}'..='\u{FDFF}' // Arabic Presentation Forms-A
        | '\u{FE70}'..='\u{FEFF}' // Arabic Presentation Forms-B
    )
}

/// Returns true if `text` contains any Devanagari or Urdu/Arabic script character.
pub fn needs_roman_urdu_translit(text: &str) -> bool {
    text.chars().any(is_indic_or_arabic_char)
}

/// Hard safety gate: strips any remaining Devanagari or Arabic/Urdu characters and
/// normalizes danda/Urdu punctuation so non-Latin script can never reach the screen.
pub fn strip_indic_and_arabic(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{0964}' | '\u{0965}' | '\u{06D4}' => out.push('.'),
            '\u{060C}' => out.push(','),
            '\u{061F}' => out.push('?'),
            '\u{061B}' => out.push(';'),
            c if is_indic_or_arabic_char(c) => {}
            c => out.push(c),
        }
    }
    collapse_spaces(&out)
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(c);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn devanagari_dict() -> &'static HashMap<&'static str, &'static str> {
    static DICT: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    DICT.get_or_init(|| {
        HashMap::from([
            // Core pronouns & particles
            ("मैं", "main"), ("मेरा", "mera"), ("मेरी", "meri"), ("मेरे", "mere"), ("मुझे", "mujhe"), ("मुझको", "mujhko"),
            ("तुम", "tum"), ("तुम्हारा", "tumhara"), ("तुम्हारी", "tumhari"), ("तुम्हारे", "tumhare"), ("तुम्हें", "tumhein"),
            ("आप", "aap"), ("आपका", "aapka"), ("आपकी", "aapki"), ("आपके", "aapke"), ("आपको", "aapko"),
            ("हम", "hum"), ("हमारा", "hamara"), ("हमारी", "hamari"), ("हमारे", "hamare"), ("हमें", "humein"),
            ("ये", "yeh"), ("यह", "yeh"), ("वो", "woh"), ("वह", "woh"),
            ("इस", "is"), ("उस", "us"), ("इन", "in"), ("उन", "un"), ("इसका", "iska"), ("उसका", "uska"),
            ("उनका", "unka"), ("उनकी", "unki"), ("उनके", "unke"), ("उन्हें", "unhein"),
            ("हूँ", "hoon"), ("हूं", "hoon"), ("है", "hai"), ("हैं", "hain"), ("हो", "ho"),
            ("था", "tha"), ("थी", "thi"), ("थे", "the"), ("थीं", "theen"),
            ("होगा", "hoga"), ("होगी", "hogi"), ("होंगे", "honge"), ("होना", "hona"), ("हुआ", "hua"), ("हुई", "hui"), ("हुए", "hue"),
            ("नहीं", "nahi"), ("नही", "nahi"), ("ना", "na"), ("मत", "mat"),
            ("हाँ", "haan"), ("हां", "haan"), ("जी", "ji"), ("ओके", "okay"), ("ठीक", "theek"), ("सही", "sahi"),
            ("अच्छा", "accha"), ("अच्छी", "acchi"), ("अच्छे", "acche"),
            ("क्या", "kya"), ("क्यों", "kyun"), ("क्योंकि", "kyunki"), ("कैसे", "kaise"), ("कैसा", "kaisa"), ("कैसी", "kaisi"),
            ("कहाँ", "kahan"), ("कहां", "kahan"), ("कब", "kab"), ("कौन", "kaun"), ("कितना", "kitna"), ("कितने", "kitne"), ("कितनी", "kitni"),
            ("और", "aur"), ("या", "ya"), ("लेकिन", "lekin"), ("मगर", "magar"), ("पर", "par"), ("पे", "pe"),
            ("में", "mein"), ("से", "se"), ("को", "ko"), ("का", "ka"), ("की", "की_fix"), ("के", "ke"), ("ने", "ne"),
            ("भी", "bhi"), ("तो", "to"), ("ही", "hi"), ("बस", "bas"), ("सिर्फ", "sirf"), ("अगर", "agar"), ("जब", "jab"), ("तब", "tab"),
            ("अभी", "abhi"), ("अब", "ab"), ("फिर", "phir"), ("बाद", "baad"), ("पहले", "pehle"), ("जल्दी", "jaldi"),
            ("बहुत", "bahut"), ("ज़्यादा", "zyada"), ("ज्यादा", "zyada"), ("थोड़ा", "thoda"), ("थोड़ी", "thodi"), ("कम", "kam"),
            ("सब", "sab"), ("सभी", "sabhi"), ("कुछ", "kuch"), ("कोई", "koi"), ("हर", "har"), ("दूसरा", "doosra"), ("दूसरे", "doosre"), ("बाकी", "baqi"),
            // Verbs
            ("कर", "kar"), ("करो", "karo"), ("करना", "karna"), ("करने", "karne"), ("करता", "karta"), ("करती", "karti"), ("करते", "karte"),
            ("किया", "kiya"), ("करें", "karein"), ("करूंगा", "karunga"), ("करूँगा", "karunga"), ("करेंगे", "karenge"),
            ("रहा", "raha"), ("रही", "rahi"), ("रहे", "rahe"),
            ("गया", "gaya"), ("गई", "gayi"), ("गए", "gaye"), ("जा", "ja"), ("जाओ", "jao"), ("जाना", "jana"), ("जाकर", "jakar"),
            ("आ", "aa"), ("आओ", "aao"), ("आना", "aana"), ("आया", "aaya"), ("आई", "aayi"), ("आए", "aaye"), ("आता", "aata"),
            ("दे", "de"), ("दो", "do"), ("देना", "dena"), ("दिया", "diya"), ("दी", "di"), ("दिए", "diye"),
            ("ले", "le"), ("लो", "lo"), ("लेना", "lena"), ("लिया", "liya"),
            ("देख", "dekh"), ("देखो", "dekho"), ("देखना", "dekhna"), ("देखा", "dekha"), ("दिखाओ", "dikhao"), ("दिखा", "dikha"),
            ("बता", "bata"), ("बताओ", "batao"), ("बताएं", "batayein"), ("बताइए", "bataiye"), ("बताना", "batana"), ("बताया", "bataya"),
            ("सुन", "sun"), ("सुनो", "suno"), ("बोल", "bol"), ("बोलो", "bolo"), ("बोलना", "bolna"), ("बोला", "bola"), ("कहा", "kaha"),
            ("चल", "chal"), ("चलो", "chalo"), ("चलना", "chalna"), ("चलता", "chalta"), ("सकता", "sakta"), ("सकती", "sakti"), ("सकते", "sakte"), ("सके", "sake"),
            ("चाहिए", "chahiye"), ("चाहता", "chahta"), ("चाहते", "chahte"), ("पड़ेगा", "padega"), ("मिलेगा", "milega"), ("मिला", "mila"), ("मिल", "mil"),
            ("लग", "lag"), ("लगा", "laga"), ("लगता", "lagta"), ("रख", "rakh"), ("रखो", "rakho"), ("रखना", "rakhna"),
            ("समझ", "samajh"), ("समझा", "samjha"), ("जानता", "janta"), ("पता", "pata"), ("काम", "kaam"), ("बात", "baat"),
            ("चीज़", "cheez"), ("चीज", "cheez"), ("चीज़ें", "cheezein"), ("चीजें", "cheezein"),
            ("सलाम", "salam"), ("अस्सलाम", "assalam"), ("शुक्रिया", "shukriya"), ("धन्यवाद", "shukriya"), ("भाई", "bhai"), ("यार", "yaar"),
            ("आज", "aaj"), ("कल", "kal"), ("दिन", "din"), ("रात", "raat"), ("वक्त", "waqt"), ("टाइम", "time"),
            // Common English tech/app loanwords written in Devanagari
            ("हेलो", "hello"), ("हाय", "hi"), ("चेक", "check"), ("कॉल", "call"), ("वॉइस", "voice"), ("साउंड", "sound"),
            ("बॉट", "bot"), ("बॉट्स", "bots"), ("ज़ेव", "Zev"), ("जेव", "Zev"), ("ज़ेवबॉट", "ZevBot"), ("कोडर", "Coder"),
            ("वेबसाइट", "website"), ("वेबसाइट्स", "websites"), ("ट्रैफिक", "traffic"), ("डेटा", "data"), ("डाटा", "data"),
            ("गूगल", "Google"), ("सर्च", "Search"), ("कंसोल", "Console"), ("एनालिटिक्स", "Analytics"),
            ("कंप्यूटर", "computer"), ("डेस्कटॉप", "desktop"), ("लैपटॉप", "laptop"), ("फोन", "phone"), ("ऐप", "app"), ("एप", "app"),
            ("सिस्टम", "system"), ("सर्वर", "server"), ("मैसेज", "message"), ("चैट", "chat"), ("रिपोर्ट", "report"),
            ("टास्क", "task"), ("स्टेटस", "status"), ("टूल", "tool"), ("टूल्स", "tools"), ("फाइल", "file"), ("फाइल्स", "files"),
            ("इमेल", "email"), ("ईमेल", "email"), ("जीमेल", "Gmail"), ("ब्राउज़र", "browser"), ("ब्राउजर", "browser"),
            ("कैप्शन", "caption"), ("कैप्शंस", "captions"), ("इंग्लिश", "English"), ("उर्दू", "Urdu"), ("हिंदी", "Hindi"), ("रोमन", "Roman"),
            ("अपडेट", "update"), ("डिप्लॉय", "deploy"), ("टेस्ट", "test"), ("रन", "run"), ("स्टार्ट", "start"), ("स्टॉप", "stop"),
            ("ओपन", "open"), ("क्लोज़", "close"), ("सेव", "save"), ("डिलीट", "delete"), ("लिस्ट", "list"), ("प्रॉब्लम", "problem"),
            ("इश्यू", "issue"), ("बग", "bug"), ("फिक्स", "fix"), ("फीचर", "feature"), ("ऑप्शन", "option"), ("सेटिंग्स", "settings"),
        ])
    })
}

fn urdu_dict() -> &'static HashMap<&'static str, &'static str> {
    static DICT: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    DICT.get_or_init(|| {
        HashMap::from([
            ("میں", "main"), ("میرا", "mera"), ("میری", "meri"), ("میرے", "mere"), ("مجھے", "mujhe"),
            ("تم", "tum"), ("تمہارا", "tumhara"), ("آپ", "aap"), ("آپکا", "aapka"), ("ہم", "hum"), ("ہمارا", "hamara"),
            ("یہ", "yeh"), ("وہ", "woh"), ("اس", "is"), ("ان", "in"), ("ہوں", "hoon"), ("ہے", "hai"), ("ہیں", "hain"), ("ہو", "ho"),
            ("تھا", "tha"), ("تھی", "thi"), ("تھے", "the"), ("ہوگا", "hoga"), ("ہوگی", "hogi"), ("ہونا", "hona"),
            ("نہیں", "nahi"), ("نہ", "na"), ("ہاں", "haan"), ("جی", "ji"), ("ٹھیک", "theek"), ("صحیح", "sahi"), ("اچھا", "accha"),
            ("کیا", "kya"), ("کیوں", "kyun"), ("کیسے", "kaise"), ("کہاں", "kahan"), ("کب", "kab"), ("کون", "kaun"),
            ("اور", "aur"), ("یا", "ya"), ("لیکن", "lekin"), ("مگر", "magar"), ("پر", "par"), ("سے", "se"), ("کو", "ko"),
            ("کا", "ka"), ("کی", "ki"), ("کے", "ke"), ("نے", "ne"), ("بھی", "bhi"), ("تو", "to"), ("ہی", "hi"), ("بس", "bas"), ("صرف", "sirf"),
            ("ابھی", "abhi"), ("اب", "ab"), ("پھر", "phir"), ("بعد", "baad"), ("پہلے", "pehle"), ("بہت", "bahut"), ("زیادہ", "zyada"),
            ("تھوڑا", "thoda"), ("سب", "sab"), ("کچھ", "kuch"), ("کوئی", "koi"), ("باقی", "baqi"), ("دوسرے", "doosre"),
            ("کر", "kar"), ("کرو", "karo"), ("کرنا", "karna"), ("کرنے", "karne"), ("کرتا", "karta"), ("کرتے", "karte"),
            ("رہا", "raha"), ("رہی", "rahi"), ("رہے", "rahe"), ("گیا", "gaya"), ("گئی", "gayi"), ("گئے", "gaye"),
            ("دیکھ", "dekh"), ("دیکھو", "dekho"), ("بتاؤ", "batao"), ("بتائیں", "batayein"), ("سنو", "suno"), ("بولو", "bolo"),
            ("چل", "chal"), ("چلو", "chalo"), ("سکتا", "sakta"), ("سکتے", "sakte"), ("چاہیے", "chahiye"), ("کام", "kaam"), ("بات", "baat"),
            ("سلام", "salam"), ("شکریہ", "shukriya"), ("بھائی", "bhai"), ("یار", "yaar"),
            ("چیک", "check"), ("کال", "call"), ("بوٹ", "bot"), ("بوٹس", "bots"), ("ویب", "web"), ("سائٹ", "site"),
            ("ٹریفک", "traffic"), ("ڈیٹا", "data"), ("گوگل", "Google"), ("سرچ", "Search"), ("کنسول", "Console"),
            ("کمپیوٹر", "computer"), ("میسج", "message"), ("رپورٹ", "report"), ("ٹاسک", "task"), ("سٹیٹس", "status"),
            ("بالکل", "bilkul"), ("گزشتہ", "guzishta"), ("پچھلے", "pichle"), ("دنوں", "dinon"), ("دن", "din"),
            ("ہفتے", "hafte"), ("مہینے", "mahine"), ("ہزار", "hazaar"), ("لاکھ", "laakh"), ("سو", "sau"),
            ("اٹھائیس", "28"), ("بارہ", "12"), ("دس", "10"), ("بیس", "20"), ("تیس", "30"),
            ("ڈاٹ", "dot"), ("لیتے", "lete"), ("دیتے", "dete"), ("دیکھتے", "dekhte"), ("کرتے", "karte"),
            ("آپکی", "aapki"), ("آپکے", "aapke"), ("کلکس", "clicks"), ("امپریشنز", "impressions"), ("وزیٹرز", "visitors"),
            ("معلومات", "maloomat"), ("نتائج", "nataij"), ("حالت", "haalat"), ("فیصد", "feesad"),
        ])
    })
}

fn devanagari_consonant(c: char, nukta: bool) -> Option<&'static str> {
    if nukta {
        return match c {
            'क' => Some("q"),
            'ख' => Some("kh"),
            'ग' => Some("gh"),
            'ज' => Some("z"),
            'ड' => Some("r"),
            'ढ' => Some("rh"),
            'फ' => Some("f"),
            'य' => Some("y"),
            _ => devanagari_consonant(c, false),
        };
    }
    match c {
        'क' => Some("k"),  'ख' => Some("kh"), 'ग' => Some("g"),  'घ' => Some("gh"), 'ङ' => Some("ng"),
        'च' => Some("ch"), 'छ' => Some("chh"),'ज' => Some("j"),  'झ' => Some("jh"), 'ञ' => Some("ny"),
        'ट' => Some("t"),  'ठ' => Some("th"), 'ड' => Some("d"),  'ढ' => Some("dh"), 'ण' => Some("n"),
        'त' => Some("t"),  'थ' => Some("th"), 'द' => Some("d"),  'ध' => Some("dh"), 'न' => Some("n"),
        'प' => Some("p"),  'फ' => Some("ph"), 'ब' => Some("b"),  'भ' => Some("bh"), 'म' => Some("m"),
        'य' => Some("y"),  'र' => Some("r"),  'ल' => Some("l"),  'ळ' => Some("l"),  'व' => Some("w"),
        'श' => Some("sh"), 'ष' => Some("sh"), 'स' => Some("s"),  'ह' => Some("h"),
        '\u{0958}' => Some("q"), '\u{0959}' => Some("kh"), '\u{095A}' => Some("gh"), '\u{095B}' => Some("z"), '\u{095C}' => Some("r"), '\u{095D}' => Some("rh"), '\u{095E}' => Some("f"),
        _ => None,
    }
}

fn devanagari_vowel(c: char) -> Option<&'static str> {
    match c {
        'अ' => Some("a"),  'आ' => Some("aa"), 'इ' => Some("i"),  'ई' => Some("ee"),
        'उ' => Some("u"),  'ऊ' => Some("oo"), 'ऋ' => Some("ri"), 'ए' => Some("e"),
        'ऐ' => Some("ai"), 'ऑ' => Some("o"),  'ओ' => Some("o"),  'औ' => Some("au"),
        'ऍ' => Some("e"),
        _ => None,
    }
}

fn devanagari_matra(c: char) -> Option<&'static str> {
    match c {
        'ा' => Some("a"),  'ि' => Some("i"),  'ी' => Some("i"),
        'ु' => Some("u"),  'ू' => Some("oo"), 'ृ' => Some("ri"),
        'े' => Some("e"),  'ै' => Some("ai"), 'ॉ' => Some("o"),
        'ो' => Some("o"),  'ौ' => Some("au"), 'ॅ' => Some("e"),
        _ => None,
    }
}

fn translit_devanagari_word(word: &str) -> String {
    if word == "की" {
        return "ki".to_string();
    }
    if let Some(&mapped) = devanagari_dict().get(word) {
        return if mapped == "की_fix" { "ki".to_string() } else { mapped.to_string() };
    }
    let chars: Vec<char> = word.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let c = chars[i];
        if let Some(v) = devanagari_vowel(c) {
            out.push_str(v);
            i += 1;
            continue;
        }
        let has_nukta = i + 1 < n && chars[i + 1] == '\u{093C}';
        if let Some(cons) = devanagari_consonant(c, has_nukta) {
            out.push_str(cons);
            i += if has_nukta { 2 } else { 1 };
            if i < n && chars[i] == '\u{094D}' {
                // Virama (halant): suppress inherent schwa
                i += 1;
            } else if i < n && devanagari_matra(chars[i]).is_some() {
                out.push_str(devanagari_matra(chars[i]).unwrap());
                i += 1;
            } else {
                // Inherent schwa: drop at end of multi-char word (natural Hindi/Urdu schwa deletion)
                let at_end = i >= n
                    || (i + 1 == n && matches!(chars[i], '\u{0901}' | '\u{0902}' | '\u{0903}'));
                let next_is_only_punct = i < n && !is_indic_or_arabic_char(chars[i]);
                if (!at_end && !next_is_only_punct) || out.len() <= 2 {
                    out.push('a');
                }
            }
            continue;
        }
        match c {
            '\u{0901}' | '\u{0902}' => out.push('n'), // chandrabindu / anusvara
            '\u{0903}' => out.push('h'),               // visarga
            '\u{093C}' | '\u{094D}' => {}
            '०'..='९' => out.push(char::from_u32('0' as u32 + (c as u32 - '०' as u32)).unwrap_or('0')),
            '\u{0964}' | '\u{0965}' => out.push('.'),
            _ if !is_indic_or_arabic_char(c) => out.push(c),
            _ => {}
        }
        i += 1;
    }
    out
}

fn translit_urdu_word(word: &str) -> String {
    if let Some(&mapped) = urdu_dict().get(word) {
        return mapped.to_string();
    }
    let mut out = String::new();
    let chars: Vec<char> = word.chars().collect();
    for (idx, &c) in chars.iter().enumerate() {
        let is_first = idx == 0;
        let is_last = idx + 1 == chars.len();
        let s = match c {
            'ا' | 'آ' | 'أ' | 'إ' => if is_first && c == 'آ' { "aa" } else { "a" },
            'ب' => "b",  'پ' => "p",  'ت' | 'ط' | 'ٹ' => "t",
            'ث' | 'س' | 'ص' => "s",  'ج' => "j",  'چ' => "ch",
            'ح' | 'ہ' | 'ھ' | 'ه' => "h",
            'خ' => "kh", 'د' | 'ڈ' => "d",  'ذ' | 'ز' | 'ض' | 'ظ' => "z",
            'ر' | 'ڑ' => "r",  'ژ' => "zh", 'ش' => "sh", 'ع' => "a",
            'غ' => "gh", 'ف' => "f",  'ق' => "q",  'ک' | 'ك' => "k",
            'گ' => "g",  'ل' => "l",  'م' => "m",  'ن' | 'ں' => "n",
            'و' => if is_first { "w" } else { "o" },
            'ی' | 'ي' => if is_first { "y" } else { "i" },
            'ے' => "e",
            'ئ' | 'ء' => if is_last { "" } else { "i" },
            'ة' => "t",
            '۰'..='۹' => {
                out.push(char::from_u32('0' as u32 + (c as u32 - '۰' as u32)).unwrap_or('0'));
                continue;
            }
            '\u{06D4}' => ".",
            '\u{060C}' => ",",
            '\u{061F}' => "?",
            c if is_indic_or_arabic_char(c) => "",
            c => {
                out.push(c);
                continue;
            }
        };
        out.push_str(s);
    }
    out
}

/// Fast zero-latency natural Roman Urdu transliterator.
/// Pure English/Latin text is returned unchanged. Any Devanagari or Urdu/Arabic words
/// are converted to readable Roman Urdu with an ironclad non-Latin strip at the end.
pub fn fast_translit_to_roman_urdu(text: &str) -> String {
    if !needs_roman_urdu_translit(text) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 16);
    let mut token = String::new();
    let mut token_script: u8 = 0; // 0 = other, 1 = devanagari, 2 = urdu/arabic

    let flush = |tok: &mut String, script: u8, dst: &mut String| {
        if tok.is_empty() {
            return;
        }
        match script {
            1 => dst.push_str(&translit_devanagari_word(tok)),
            2 => dst.push_str(&translit_urdu_word(tok)),
            _ => dst.push_str(tok),
        }
        tok.clear();
    };

    for c in text.chars() {
        let script = if matches!(c, '\u{0900}'..='\u{097F}' | '\u{A8E0}'..='\u{A8FF}')
            && !matches!(c, '\u{0964}' | '\u{0965}')
        {
            1
        } else if is_indic_or_arabic_char(c)
            && !matches!(c, '\u{06D4}' | '\u{060C}' | '\u{061F}' | '\u{061B}')
        {
            2
        } else {
            0
        };
        if script != token_script {
            flush(&mut token, token_script, &mut out);
            token_script = script;
        }
        token.push(c);
    }
    flush(&mut token, token_script, &mut out);
    strip_indic_and_arabic(&out)
}

/// Calls a fast Gemini Flash Lite model to produce natural, idiomatic Roman Urdu
/// for captions that arrived in Devanagari or Urdu/Arabic script.
/// Falls back cleanly to None on timeout or error (caller keeps fast transliteration).
pub async fn llm_translit_to_roman_urdu(api_key: &str, text: &str) -> Option<String> {
    if api_key.trim().is_empty() || !needs_roman_urdu_translit(text) {
        return None;
    }
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(1600))
        .build()
        .ok()?;

    let prompt = format!(
        "Convert this speech caption into natural, everyday Roman Urdu (Latin alphabet).          Keep English words in normal English spelling. Preserve exact meaning and punctuation.          Output ONLY the converted caption text with ZERO Devanagari, Hindi, Urdu, or Arabic characters.\n\n{text}"
    );

    for model in TRANSLIT_MODELS {
        let url = format!("{GEMINI_REST_BASE}/{model}:generateContent?key={api_key}");
        let mut gen_cfg = json!({
            "temperature": 0.0,
            "maxOutputTokens": 256,
        });
        if model.starts_with("gemini-2.5") {
            gen_cfg["thinkingConfig"] = json!({ "thinkingBudget": 0 });
        }
        let body = json!({
            "contents": [{ "role": "user", "parts": [{ "text": prompt }] }],
            "generationConfig": gen_cfg,
        });
        let Ok(resp) = client.post(&url).json(&body).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(val) = resp.json::<serde_json::Value>().await else {
            continue;
        };
        let Some(raw) = val["candidates"][0]["content"]["parts"][0]["text"].as_str() else {
            continue;
        };
        let cleaned = strip_indic_and_arabic(raw.trim().trim_matches('"'));
        if !cleaned.is_empty() && !needs_roman_urdu_translit(&cleaned) {
            return Some(cleaned);
        }
    }
    None
}

/// Generates one soft, smooth, satisfying marimba-like working chime pulse ("tun")
/// as 24 kHz mono signed 16-bit little-endian PCM.
/// `step` cycles gently across a warm pentatonic triad (C5, E5, G5) so repeating
/// pulses sound subtle and musical rather than monotonous.
pub fn generate_working_chime_pcm24k(step: usize) -> Vec<u8> {
    const SAMPLE_RATE: f64 = 24_000.0;
    const DURATION_MS: usize = 240;
    const SAMPLES: usize = (24_000 * DURATION_MS) / 1000; // 5760 samples = 11520 bytes (even)
    const ATTACK_SAMPLES: usize = 336; // 14 ms smooth raised-cosine attack
    const RELEASE_SAMPLES: usize = 480; // 20 ms smooth tail fade
    const PEAK_AMP: f64 = 0.072; // Low, gentle, non-intrusive volume

    const FREQS: [f64; 3] = [523.25, 659.25, 587.33]; // Warm C5 -> E5 -> D5 gentle pulse
    let f0 = FREQS[step % FREQS.len()];
    let f1 = f0 * 2.0;

    let mut out = Vec::with_capacity(SAMPLES * 2);
    for i in 0..SAMPLES {
        let t = i as f64 / SAMPLE_RATE;
        // Smooth raised-cosine attack
        let attack = if i < ATTACK_SAMPLES {
            0.5 * (1.0 - (std::f64::consts::PI * (i as f64) / (ATTACK_SAMPLES as f64)).cos())
        } else {
            1.0
        };
        // Smooth exponential decay + final raised-cosine release to guarantee zero click
        let decay = (-t * 14.5).exp();
        let release = if i + RELEASE_SAMPLES >= SAMPLES {
            let r = (SAMPLES - 1 - i) as f64 / (RELEASE_SAMPLES as f64);
            0.5 * (1.0 - (std::f64::consts::PI * r).cos())
        } else {
            1.0
        };
        let env = attack * decay * release;
        let tone = (2.0 * std::f64::consts::PI * f0 * t).sin() * 0.84
            + (2.0 * std::f64::consts::PI * f1 * t).sin() * 0.16 * (-t * 22.0).exp();
        let sample = (tone * env * PEAK_AMP * i16::MAX as f64).round() as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_passes_through_unchanged() {
        let s = "Checking Google Search Console for example.com right now.";
        assert!(!needs_roman_urdu_translit(s));
        assert_eq!(fast_translit_to_roman_urdu(s), s);
    }

    #[test]
    fn hindi_devanagari_converts_to_natural_roman_urdu_with_zero_devanagari() {
        let input = "हाँ, मैं अभी गूगल सर्च कंसोल चेक कर रहा हूँ।";
        assert!(needs_roman_urdu_translit(input));
        let out = fast_translit_to_roman_urdu(input);
        assert!(!needs_roman_urdu_translit(&out), "leftover non-latin: {out}");
        assert!(out.to_lowercase().contains("haan"), "got: {out}");
        assert!(out.to_lowercase().contains("main"), "got: {out}");
        assert!(out.to_lowercase().contains("check"), "got: {out}");
        assert!(out.to_lowercase().contains("hoon"), "got: {out}");
    }

    #[test]
    fn urdu_arabic_script_converts_to_roman_urdu_with_zero_arabic() {
        let input = "ہاں، میں ابھی ویب سائٹ کا ٹریفک چیک کر رہا ہوں۔";
        assert!(needs_roman_urdu_translit(input));
        let out = fast_translit_to_roman_urdu(input);
        assert!(!needs_roman_urdu_translit(&out), "leftover non-latin: {out}");
        assert!(out.to_lowercase().contains("haan"), "got: {out}");
        assert!(out.to_lowercase().contains("traffic"), "got: {out}");
        assert!(out.to_lowercase().contains("check"), "got: {out}");
    }

    #[test]
    fn working_chime_is_valid_soft_pcm16_24k() {
        let pcm = generate_working_chime_pcm24k(0);
        assert_eq!(pcm.len(), 5760 * 2);
        assert_eq!(pcm.len() % 2, 0);
        let mut max_abs: i32 = 0;
        for chunk in pcm.chunks_exact(2) {
            let s = i16::from_le_bytes([chunk[0], chunk[1]]) as i32;
            max_abs = max_abs.max(s.abs());
        }
        // Soft audible chime: non-silent (> 500) and gentle (< 4000 out of 32767)
        assert!(max_abs > 500 && max_abs < 4000, "unexpected chime peak: {max_abs}");
        // Starts and ends at ~0 (no click)
        let first = i16::from_le_bytes([pcm[0], pcm[1]]).abs();
        let last = i16::from_le_bytes([pcm[pcm.len() - 2], pcm[pcm.len() - 1]]).abs();
        assert!(first < 5 && last < 5, "chime edge click: first={first}, last={last}");
    }
}
