//! Built-in missing LaTeX math symbol definitions and macOS STIX serif fallback rendering.
//!
//! Covers rare symbols absent from RaTeX 0.1.16 / bundled KaTeX fonts, including:
//! - Cyrillic / OT2 letters used in math (notably `\Sha` for the Tate–Shafarevich group in BSD)
//! - Archaic and upright Greek letters (`\Digamma`, `\Koppa`, `\sampi`, `\upalpha`..`\upomega`, ...)
//! - Extended relations, turnstiles, and negated relations (`\Perp`, `\indep`, `\Dashv`, `\defeq`, ...)
//! - Binary / big operators & linear logic (`\shuffle`, `\invamp`, `\bigsqcap`, `\boxslash`, ...)
//! - Extended integrals (`\fint`, `\sumint`, `\intbar`, `\intclockwise`, `\ointclockwise`, `\sqint`, ...)
//! - Extended arrows (`\mapsfrom`, `\Longmapsfrom`, `\Longmapsto`, `\longrightsquigarrow`, `\lightning`, ...)
//! - Double / bag / Z-notation delimiters (`\llangle`, `\rrangle`, `\lParen`, `\rParen`, `\lbag`, `\Vvert`, ...)
//! - Double-struck digits & aliases (`\bbone`, `\bbzero`, `\mathds{1}`, `\mathbbm{1}`, `\mathbb{1}`, ...)
//! - Miscellaneous LaTeX symbols (`\iddots`, `\dprime`, `\diameter`, `\permil`, `\varspadesuit`, ...)
//! - Standard missing AMS / number-theory / analysis operators (`\Sel`, `\Reg`, `\Frob`, `\Gal`, `\Hom`, ...)
//!
//! User vault macros (`.obsidian-rs/macros.tex`) and document-local `\newcommand`/`\def`
//! definitions always take precedence over these built-ins.

use std::sync::OnceLock;

use ratex_font::FontId;
use ratex_types::display_item::{DisplayItem, DisplayList};
use ratex_types::Color;

use crate::macros::{MacroDef, MacroRegistry};

/// A rare glyph intercepted from a `DisplayList` so macOS CoreText can render it
/// with STIX serif outlines instead of falling back to sans-serif system fonts.
#[derive(Debug, Clone, Copy)]
pub struct StixGlyphOverlay {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub ch: char,
    pub bold: bool,
    pub color: Color,
}

#[derive(Debug, Clone, Copy)]
enum AtomKind {
    Ord,
    Rel,
    Bin,
    Open,
    Close,
    Op,
}

impl AtomKind {
    fn wrapper(self) -> &'static str {
        match self {
            Self::Ord => r"\mathord",
            Self::Rel => r"\mathrel",
            Self::Bin => r"\mathbin",
            Self::Open => r"\mathopen",
            Self::Close => r"\mathclose",
            Self::Op => r"\mathop",
        }
    }
}

/// Pure KaTeX/RaTeX macro definitions (zero system-font dependency, works on all platforms).
const PURE_LATEX_MACROS: &str = r#"
% Negated relations & synonyms missing from RaTeX 0.1.16
\newcommand{\nequiv}{\not\equiv}
\newcommand{\napprox}{\not\approx}
\newcommand{\nsimeq}{\not\simeq}
\newcommand{\nasymp}{\not\asymp}
\newcommand{\nsubset}{\not\subset}
\newcommand{\nsupset}{\not\supset}
\newcommand{\nsqsubseteq}{\not\sqsubseteq}
\newcommand{\nsqsupseteq}{\not\sqsupseteq}
\newcommand{\npreccurlyeq}{\not\preccurlyeq}
\newcommand{\nsucccurlyeq}{\not\succcurlyeq}
\newcommand{\nlessgtr}{\not\lessgtr}
\newcommand{\ngtrless}{\not\gtrless}
\newcommand{\nLongleftarrow}{\not\Longleftarrow}
\newcommand{\nLongrightarrow}{\not\Longrightarrow}
\newcommand{\nLongleftrightarrow}{\not\Longleftrightarrow}
\newcommand{\nperp}{\not\perp}
\newcommand{\nowns}{\notni}
\newcommand{\notowns}{\notni}
\newcommand{\nni}{\notni}
\newcommand{\nin}{\notin}
\newcommand{\divides}{\mid}
\newcommand{\ndivides}{\nmid}
\newcommand{\notdivides}{\nmid}

% Relation / operator / arrow aliases
\newcommand{\forces}{\Vdash}
\newcommand{\rightmodels}{\vDash}
\newcommand{\defeq}{\mathrel{\stackrel{\tiny\mathrm{def}}{=}}}
\newcommand{\eqdef}{\mathrel{\stackrel{\tiny\mathrm{def}}{=}}}
\newcommand{\questeq}{\mathrel{\stackrel{\tiny?}{=}}}
\newcommand{\wedgeeq}{\mathrel{\stackrel{\tiny\wedge}{=}}}
\newcommand{\veeeq}{\mathrel{\stackrel{\tiny\vee}{=}}}
\newcommand{\stareq}{\mathrel{\stackrel{\scriptsize\star}{=}}}
\newcommand{\corresponds}{\mathrel{\widehat{=}}}
\newcommand{\dasharrow}{\dashrightarrow}
\newcommand{\Proportion}{\dblcolon}
\newcommand{\proportion}{\dblcolon}
\newcommand{\Colon}{\dblcolon}
\newcommand{\wreath}{\wr}
\newcommand{\varbigcirc}{\bigcirc}
\newcommand{\varodot}{\odot}
\newcommand{\varoplus}{\oplus}
\newcommand{\varotimes}{\otimes}
\newcommand{\varoslash}{\oslash}
\newcommand{\varominus}{\ominus}
\newcommand{\varsqcap}{\sqcap}
\newcommand{\varsqcup}{\sqcup}
\newcommand{\varcap}{\cap}
\newcommand{\varcup}{\cup}
\newcommand{\varwedge}{\wedge}
\newcommand{\varvee}{\vee}
\newcommand{\varcurlyvee}{\curlyvee}
\newcommand{\varcurlywedge}{\curlywedge}
\newcommand{\bigcurlyvee}{\bigvee}
\newcommand{\bigcurlywedge}{\bigwedge}
\newcommand{\bigbox}{\square}
\newcommand{\obslash}{\oslash}
\newcommand{\ocirc}{\circledcirc}
\newcommand{\oast}{\circledast}
\newcommand{\boxempty}{\square}
\newcommand{\nand}{\barwedge}
\newcommand{\xor}{\veebar}
\newcommand{\nor}{\mathbin{\overline{\vee}}}
\newcommand{\varparallel}{\parallel}
\newcommand{\nvarparallel}{\nparallel}
\newcommand{\varint}{\int}
\newcommand{\varoint}{\oint}
\newcommand{\varoiint}{\oiint}
\newcommand{\varoiiint}{\oiiint}
\newcommand{\hdots}{\ldots}
\newcommand{\ot}{\leftarrow}
\newcommand{\rightharpoons}{\rightleftharpoons}
\newcommand{\leftharpoons}{\leftrightharpoons}
\newcommand{\longhookrightarrow}{\hookrightarrow}
\newcommand{\longhookleftarrow}{\hookleftarrow}
\newcommand{\longtwoheadrightarrow}{\twoheadrightarrow}
\newcommand{\longtwoheadleftarrow}{\twoheadleftarrow}
\newcommand{\shortrightarrow}{\rightarrow}
\newcommand{\shortleftarrow}{\leftarrow}
\newcommand{\shortuparrow}{\uparrow}
\newcommand{\shortdownarrow}{\downarrow}
\newcommand{\xequal}[2][]{\xlongequal[#1]{#2}}
\newcommand{\xequiv}[2][]{\mathrel{\overset{#2}{\underset{#1}{\equiv}}}}
\newcommand{\xcong}[2][]{\mathrel{\overset{#2}{\underset{#1}{\cong}}}}
\newcommand{\xsim}[2][]{\mathrel{\overset{#2}{\underset{#1}{\sim}}}}
\newcommand{\xsimeq}[2][]{\mathrel{\overset{#2}{\underset{#1}{\simeq}}}}
\newcommand{\xmapsfrom}[2][]{\mathrel{\overset{#2}{\underset{#1}{\longmapsfrom}}}}
\newcommand{\lBrack}{\llbracket}
\newcommand{\rBrack}{\rrbracket}
\newcommand{\lsem}{\llbracket}
\newcommand{\rsem}{\rrbracket}
\newcommand{\llceil}{\mathopen{\lceil\mkern-3.5mu\lceil}}
\newcommand{\rrceil}{\mathclose{\rceil\mkern-3.5mu\rceil}}
\newcommand{\llfloor}{\mathopen{\lfloor\mkern-3.5mu\lfloor}}
\newcommand{\rrfloor}{\mathclose{\rfloor\mkern-3.5mu\rfloor}}
\newcommand{\varangle}{\measuredangle}
\newcommand{\rightangle}{\mathord{\text{∟}}}
\newcommand{\ohm}{\Omega}
\newcommand{\Ohm}{\Omega}
\newcommand{\textohm}{\Omega}
\newcommand{\qed}{\blacksquare}
\newcommand{\QED}{\blacksquare}
\newcommand{\mathsection}{\S}
\newcommand{\mathparagraph}{\P}
\newcommand{\mathpilcrow}{\P}
\newcommand{\mathdollar}{\$}
\newcommand{\mathdagger}{\dagger}
\newcommand{\mathddagger}{\ddagger}
\newcommand{\overparen}[1]{\overgroup{#1}}
\newcommand{\underparen}[1]{\undergroup{#1}}
\newcommand{\wideparen}[1]{\overgroup{#1}}
\newcommand{\overarc}[1]{\overgroup{#1}}
\newcommand{\underarc}[1]{\undergroup{#1}}
\newcommand{\undertilde}[1]{\utilde{#1}}
\newcommand{\with}{\mathbin{\&}}

% Blackboard bold aliases (digits 0-9 handled by rewrite_bb_digits)
\newcommand{\mathds}[1]{\mathbb{#1}}
\newcommand{\mathbbm}[1]{\mathbb{#1}}
\newcommand{\mathbbol}[1]{\mathbb{#1}}
\newcommand{\bbold}[1]{\mathbb{#1}}
\newcommand{\BbbA}{\mathbb{A}}
\newcommand{\BbbB}{\mathbb{B}}
\newcommand{\BbbC}{\mathbb{C}}
\newcommand{\BbbD}{\mathbb{D}}
\newcommand{\BbbE}{\mathbb{E}}
\newcommand{\BbbF}{\mathbb{F}}
\newcommand{\BbbG}{\mathbb{G}}
\newcommand{\BbbH}{\mathbb{H}}
\newcommand{\BbbI}{\mathbb{I}}
\newcommand{\BbbJ}{\mathbb{J}}
\newcommand{\BbbK}{\mathbb{K}}
\newcommand{\BbbL}{\mathbb{L}}
\newcommand{\BbbM}{\mathbb{M}}
\newcommand{\BbbN}{\mathbb{N}}
\newcommand{\BbbO}{\mathbb{O}}
\newcommand{\BbbP}{\mathbb{P}}
\newcommand{\BbbQ}{\mathbb{Q}}
\newcommand{\BbbR}{\mathbb{R}}
\newcommand{\BbbS}{\mathbb{S}}
\newcommand{\BbbT}{\mathbb{T}}
\newcommand{\BbbU}{\mathbb{U}}
\newcommand{\BbbV}{\mathbb{V}}
\newcommand{\BbbW}{\mathbb{W}}
\newcommand{\BbbX}{\mathbb{X}}
\newcommand{\BbbY}{\mathbb{Y}}
\newcommand{\BbbZ}{\mathbb{Z}}

% Greek aliases already present in KaTeX fonts
\newcommand{\varomicron}{o}
\newcommand{\varvarepsilon}{\varepsilon}
\newcommand{\straighttheta}{\theta}
\newcommand{\straightphi}{\phi}
\newcommand{\straightepsilon}{\epsilon}

% Standard missing AMS / number-theory / algebra / analysis operators
\DeclareMathOperator{\Sel}{Sel}
\DeclareMathOperator{\Reg}{Reg}
\DeclareMathOperator{\Frob}{Frob}
\DeclareMathOperator{\tors}{tors}
\DeclareMathOperator{\Gal}{Gal}
\DeclareMathOperator{\Hom}{Hom}
\DeclareMathOperator{\End}{End}
\DeclareMathOperator{\Aut}{Aut}
\DeclareMathOperator{\Ext}{Ext}
\DeclareMathOperator{\Tor}{Tor}
\DeclareMathOperator{\Spec}{Spec}
\DeclareMathOperator{\Proj}{Proj}
\DeclareMathOperator{\Pic}{Pic}
\DeclareMathOperator{\Cl}{Cl}
\DeclareMathOperator{\Div}{Div}
\DeclareMathOperator{\Jac}{Jac}
\DeclareMathOperator{\Alb}{Alb}
\DeclareMathOperator{\NS}{NS}
\DeclareMathOperator{\Br}{Br}
\DeclareMathOperator{\CH}{CH}
\DeclareMathOperator{\ord}{ord}
\DeclareMathOperator{\coker}{coker}
\DeclareMathOperator{\coim}{coim}
\DeclareMathOperator{\corank}{corank}
\DeclareMathOperator{\lcm}{lcm}
\DeclareMathOperator{\sgn}{sgn}
\DeclareMathOperator{\sign}{sign}
\DeclareMathOperator{\supp}{supp}
\DeclareMathOperator{\Span}{span}
\DeclareMathOperator{\codim}{codim}
\DeclareMathOperator{\vol}{vol}
\DeclareMathOperator{\Vol}{Vol}
\DeclareMathOperator{\id}{id}
\DeclareMathOperator{\Id}{Id}
\DeclareMathOperator{\im}{im}
\DeclareMathOperator{\Res}{Res}
\DeclareMathOperator{\res}{res}
\DeclareMathOperator{\Ind}{Ind}
\DeclareMathOperator{\Coind}{Coind}
\DeclareMathOperator{\Ann}{Ann}
\DeclareMathOperator{\Ass}{Ass}
\DeclareMathOperator{\Frac}{Frac}
\DeclareMathOperator{\Mat}{Mat}
\DeclareMathOperator{\Hess}{Hess}
\DeclareMathOperator{\GL}{GL}
\DeclareMathOperator{\SL}{SL}
\DeclareMathOperator{\PGL}{PGL}
\DeclareMathOperator{\PSL}{PSL}
\DeclareMathOperator{\SO}{SO}
\DeclareMathOperator{\SU}{SU}
\DeclareMathOperator{\Sp}{Sp}
\DeclareMathOperator{\Sym}{Sym}
\DeclareMathOperator{\Alt}{Alt}
\DeclareMathOperator{\Lie}{Lie}
\DeclareMathOperator{\Ad}{Ad}
\DeclareMathOperator{\ad}{ad}
\DeclareMathOperator{\Der}{Der}
\DeclareMathOperator*{\colim}{colim}
\DeclareMathOperator{\Var}{Var}
\DeclareMathOperator{\Cov}{Cov}
\DeclareMathOperator{\Corr}{Corr}
\DeclareMathOperator{\Li}{Li}
\DeclareMathOperator{\li}{li}
\DeclareMathOperator{\Ei}{Ei}
\DeclareMathOperator{\erf}{erf}
\DeclareMathOperator{\erfc}{erfc}
\DeclareMathOperator{\sech}{sech}
\DeclareMathOperator{\csch}{csch}
\DeclareMathOperator{\arcsec}{arcsec}
\DeclareMathOperator{\arccsc}{arccsc}
\DeclareMathOperator{\arccot}{arccot}
\DeclareMathOperator{\arcsinh}{arcsinh}
\DeclareMathOperator{\arccosh}{arccosh}
\DeclareMathOperator{\arctanh}{arctanh}
\DeclareMathOperator{\arsinh}{arsinh}
\DeclareMathOperator{\arcosh}{arcosh}
\DeclareMathOperator{\artanh}{artanh}
\DeclareMathOperator{\grad}{grad}
\DeclareMathOperator{\curl}{curl}
\DeclareMathOperator{\rot}{rot}
"#;

/// Unicode math / Cyrillic / archaic Greek symbols backed by STIX serif fonts on macOS
/// (and system Unicode fallback on other platforms).
///
/// Format: `(macro_name_without_backslash, codepoint, atom_class)`.
const STIX_SYMBOLS: &[(&str, char, AtomKind)] = &[
    // ── Cyrillic / OT2 (Tate–Shafarevich group in BSD conjecture & Russian math letters) ──
    ("Sha", '\u{0428}', AtomKind::Ord),
    ("CYRSH", '\u{0428}', AtomKind::Ord),
    ("sha", '\u{0448}', AtomKind::Ord),
    ("cyrsh", '\u{0448}', AtomKind::Ord),
    ("CYRSHCH", '\u{0429}', AtomKind::Ord),
    ("cyrshch", '\u{0449}', AtomKind::Ord),
    ("CYRZH", '\u{0416}', AtomKind::Ord),
    ("cyrzh", '\u{0436}', AtomKind::Ord),
    ("Zhe", '\u{0416}', AtomKind::Ord),
    ("CYRYA", '\u{042F}', AtomKind::Ord),
    ("cyrya", '\u{044F}', AtomKind::Ord),
    ("Ya", '\u{042F}', AtomKind::Ord),
    ("CYRCH", '\u{0427}', AtomKind::Ord),
    ("cyrch", '\u{0447}', AtomKind::Ord),
    ("Cha", '\u{0427}', AtomKind::Ord),
    ("CYRBE", '\u{0411}', AtomKind::Ord),
    ("cyrbe", '\u{0431}', AtomKind::Ord),
    ("Be", '\u{0411}', AtomKind::Ord),
    ("CYRD", '\u{0414}', AtomKind::Ord),
    ("cyrd", '\u{0434}', AtomKind::Ord),
    ("CYRI", '\u{0418}', AtomKind::Ord),
    ("cyri", '\u{0438}', AtomKind::Ord),
    ("CYRL", '\u{041B}', AtomKind::Ord),
    ("cyrl", '\u{043B}', AtomKind::Ord),
    ("CYRJE", '\u{0408}', AtomKind::Ord),
    ("cyrje", '\u{0458}', AtomKind::Ord),
    ("CYRYU", '\u{042E}', AtomKind::Ord),
    ("cyryu", '\u{044E}', AtomKind::Ord),
    ("CYRZE", '\u{0417}', AtomKind::Ord),
    ("cyrze", '\u{0437}', AtomKind::Ord),
    ("CYREF", '\u{0424}', AtomKind::Ord),
    ("cyref", '\u{0444}', AtomKind::Ord),
    ("CYRYO", '\u{0401}', AtomKind::Ord),
    ("cyryo", '\u{0451}', AtomKind::Ord),
    ("CYRE", '\u{042D}', AtomKind::Ord),
    ("cyre", '\u{044D}', AtomKind::Ord),

    // ── Archaic & upright Greek ──
    ("Digamma", '\u{03DC}', AtomKind::Ord),
    ("Qoppa", '\u{03D8}', AtomKind::Ord),
    ("qoppa", '\u{03D9}', AtomKind::Ord),
    ("Koppa", '\u{03DE}', AtomKind::Ord),
    ("koppa", '\u{03DF}', AtomKind::Ord),
    ("Sampi", '\u{03E0}', AtomKind::Ord),
    ("sampi", '\u{03E1}', AtomKind::Ord),
    ("Stigma", '\u{03DA}', AtomKind::Ord),
    ("stigma", '\u{03DB}', AtomKind::Ord),
    ("varbeta", '\u{03D0}', AtomKind::Ord),
    ("upalpha", '\u{03B1}', AtomKind::Ord),
    ("upbeta", '\u{03B2}', AtomKind::Ord),
    ("upgamma", '\u{03B3}', AtomKind::Ord),
    ("updelta", '\u{03B4}', AtomKind::Ord),
    ("upepsilon", '\u{03F5}', AtomKind::Ord),
    ("upvarepsilon", '\u{03B5}', AtomKind::Ord),
    ("upzeta", '\u{03B6}', AtomKind::Ord),
    ("upeta", '\u{03B7}', AtomKind::Ord),
    ("uptheta", '\u{03B8}', AtomKind::Ord),
    ("upvartheta", '\u{03D1}', AtomKind::Ord),
    ("upiota", '\u{03B9}', AtomKind::Ord),
    ("upkappa", '\u{03BA}', AtomKind::Ord),
    ("uplambda", '\u{03BB}', AtomKind::Ord),
    ("upmu", '\u{03BC}', AtomKind::Ord),
    ("upnu", '\u{03BD}', AtomKind::Ord),
    ("upxi", '\u{03BE}', AtomKind::Ord),
    ("uppi", '\u{03C0}', AtomKind::Ord),
    ("upvarpi", '\u{03D6}', AtomKind::Ord),
    ("uprho", '\u{03C1}', AtomKind::Ord),
    ("upvarrho", '\u{03F1}', AtomKind::Ord),
    ("upsigma", '\u{03C3}', AtomKind::Ord),
    ("upvarsigma", '\u{03C2}', AtomKind::Ord),
    ("uptau", '\u{03C4}', AtomKind::Ord),
    ("upupsilon", '\u{03C5}', AtomKind::Ord),
    ("upphi", '\u{03D5}', AtomKind::Ord),
    ("upvarphi", '\u{03C6}', AtomKind::Ord),
    ("upchi", '\u{03C7}', AtomKind::Ord),
    ("uppsi", '\u{03C8}', AtomKind::Ord),
    ("upomega", '\u{03C9}', AtomKind::Ord),
    ("uppartial", '\u{2202}', AtomKind::Ord),

    // ── Extended relations & turnstiles ──
    ("Perp", '\u{2AEB}', AtomKind::Rel),
    ("indep", '\u{2AEB}', AtomKind::Rel),
    ("independent", '\u{2AEB}', AtomKind::Rel),
    ("Dashv", '\u{2AE4}', AtomKind::Rel),
    ("leftmodels", '\u{2AE4}', AtomKind::Rel),
    ("dashV", '\u{2AE3}', AtomKind::Rel),
    ("DashV", '\u{2AE5}', AtomKind::Rel),
    ("nDashv", '\u{2AE6}', AtomKind::Rel),
    ("VDash", '\u{22AB}', AtomKind::Rel),
    ("measeq", '\u{225E}', AtomKind::Rel),
    ("triangleeq", '\u{225C}', AtomKind::Rel),
    ("simneqq", '\u{2246}', AtomKind::Rel),
    ("sqsubsetneq", '\u{22E4}', AtomKind::Rel),
    ("sqsupsetneq", '\u{22E5}', AtomKind::Rel),
    ("interleave", '\u{2AF4}', AtomKind::Rel),
    ("sslash", '\u{2AFD}', AtomKind::Bin),
    ("talloblong", '\u{2AFE}', AtomKind::Bin),
    ("fatsemi", '\u{2A3E}', AtomKind::Bin),
    ("leftouterjoin", '\u{27D5}', AtomKind::Bin),
    ("rightouterjoin", '\u{27D6}', AtomKind::Bin),
    ("fullouterjoin", '\u{27D7}', AtomKind::Bin),
    ("leftJoin", '\u{27D5}', AtomKind::Bin),
    ("rightJoin", '\u{27D6}', AtomKind::Bin),
    ("fullJoin", '\u{27D7}', AtomKind::Bin),
    ("naturaljoin", '\u{2A1D}', AtomKind::Bin),
    ("leftslice", '\u{2AA6}', AtomKind::Rel),
    ("rightslice", '\u{2AA7}', AtomKind::Rel),
    ("multimapinv", '\u{27DC}', AtomKind::Rel),
    ("multimapboth", '\u{29DF}', AtomKind::Rel),
    ("strictif", '\u{297C}', AtomKind::Rel),
    ("strictfi", '\u{297D}', AtomKind::Rel),
    ("merge", '\u{2AD8}', AtomKind::Rel),

    // ── Binary operators, big ops, linear logic & stmaryrd ──
    ("shuffle", '\u{29E2}', AtomKind::Bin),
    ("invamp", '\u{214B}', AtomKind::Bin),
    ("parr", '\u{214B}', AtomKind::Bin),
    ("bindnasrepma", '\u{214B}', AtomKind::Bin),
    ("Yup", '\u{2144}', AtomKind::Ord),
    ("turnediota", '\u{2129}', AtomKind::Ord),
    ("bigsqcap", '\u{2A05}', AtomKind::Op),
    ("biginterleave", '\u{2AFC}', AtomKind::Op),
    ("bigparallel", '\u{2AFF}', AtomKind::Op),
    ("bigtimes", '\u{2A09}', AtomKind::Op),
    ("doubleplus", '\u{29FA}', AtomKind::Bin),
    ("tripleplus", '\u{29FB}', AtomKind::Bin),
    ("boxslash", '\u{29C4}', AtomKind::Bin),
    ("boxbslash", '\u{29C5}', AtomKind::Bin),
    ("boxast", '\u{29C6}', AtomKind::Bin),
    ("boxcircle", '\u{29C7}', AtomKind::Bin),
    ("boxbox", '\u{29C8}', AtomKind::Bin),
    ("boxbar", '\u{25EB}', AtomKind::Bin),
    ("obar", '\u{233D}', AtomKind::Bin),
    ("baro", '\u{29B6}', AtomKind::Bin),
    ("circledbar", '\u{29B6}', AtomKind::Bin),
    ("circledbslash", '\u{29B8}', AtomKind::Bin),
    ("olessthan", '\u{29C0}', AtomKind::Bin),
    ("ogreaterthan", '\u{29C1}', AtomKind::Bin),
    ("odiv", '\u{2A38}', AtomKind::Bin),
    ("dotminus", '\u{2238}', AtomKind::Bin),
    ("dotdiv", '\u{2238}', AtomKind::Bin),
    ("dottimes", '\u{2A30}', AtomKind::Bin),
    ("bbslash", '\u{29F5}', AtomKind::Bin),

    // ── Extended integrals (esint / txfonts / unicode-math) ──
    ("fint", '\u{2A0F}', AtomKind::Op),
    ("dashint", '\u{2A0F}', AtomKind::Op),
    ("intbar", '\u{2A0D}', AtomKind::Op),
    ("intBar", '\u{2A0E}', AtomKind::Op),
    ("sumint", '\u{2A0B}', AtomKind::Op),
    ("intclockwise", '\u{2231}', AtomKind::Op),
    ("ointclockwise", '\u{2232}', AtomKind::Op),
    ("varointclockwise", '\u{2232}', AtomKind::Op),
    ("ointctrclockwise", '\u{2233}', AtomKind::Op),
    ("varointctrclockwise", '\u{2233}', AtomKind::Op),
    ("cirfnint", '\u{2A10}', AtomKind::Op),
    ("awint", '\u{2A11}', AtomKind::Op),
    ("rppolint", '\u{2A12}', AtomKind::Op),
    ("scpolint", '\u{2A13}', AtomKind::Op),
    ("npolint", '\u{2A14}', AtomKind::Op),
    ("pointint", '\u{2A15}', AtomKind::Op),
    ("sqint", '\u{2A16}', AtomKind::Op),
    ("intlarhk", '\u{2A17}', AtomKind::Op),
    ("intx", '\u{2A18}', AtomKind::Op),
    ("intcap", '\u{2A19}', AtomKind::Op),
    ("intcup", '\u{2A1A}', AtomKind::Op),
    ("landupint", '\u{2A1B}', AtomKind::Op),
    ("landdownint", '\u{2A1C}', AtomKind::Op),

    // ── Extended arrows ──
    ("mapsfrom", '\u{21A4}', AtomKind::Rel),
    ("Mapsfrom", '\u{2906}', AtomKind::Rel),
    ("Mapsto", '\u{2907}', AtomKind::Rel),
    ("longmapsfrom", '\u{27FB}', AtomKind::Rel),
    ("Longmapsfrom", '\u{27FD}', AtomKind::Rel),
    ("Longmapsto", '\u{27FE}', AtomKind::Rel),
    ("longrightsquigarrow", '\u{27FF}', AtomKind::Rel),
    ("leftsquigarrow", '\u{21DC}', AtomKind::Rel),
    ("leftdasharrow", '\u{21E0}', AtomKind::Rel),
    ("updasharrow", '\u{21E1}', AtomKind::Rel),
    ("rightdasharrow", '\u{21E2}', AtomKind::Rel),
    ("downdasharrow", '\u{21E3}', AtomKind::Rel),
    ("updownarrows", '\u{21C5}', AtomKind::Rel),
    ("downuparrows", '\u{21F5}', AtomKind::Rel),
    ("twoheaduparrow", '\u{219F}', AtomKind::Rel),
    ("twoheaddownarrow", '\u{21A1}', AtomKind::Rel),
    ("Ldsh", '\u{21B2}', AtomKind::Rel),
    ("Rdsh", '\u{21B3}', AtomKind::Rel),
    ("Uuparrow", '\u{290A}', AtomKind::Rel),
    ("Ddownarrow", '\u{290B}', AtomKind::Rel),
    ("lightning", '\u{21AF}', AtomKind::Rel),
    ("righttoleftarrow", '\u{21BB}', AtomKind::Rel),
    ("lefttorightarrow", '\u{21BA}', AtomKind::Rel),
    ("leftarrowtriangle", '\u{21FD}', AtomKind::Rel),
    ("rightarrowtriangle", '\u{21FE}', AtomKind::Rel),
    ("leftrightarrowtriangle", '\u{21FF}', AtomKind::Rel),
    ("neswarrow", '\u{2921}', AtomKind::Rel),
    ("nwsearrow", '\u{2922}', AtomKind::Rel),

    // ── Rare delimiters & brackets ──
    ("llangle", '\u{27EA}', AtomKind::Open),
    ("rrangle", '\u{27EB}', AtomKind::Close),
    ("lAngle", '\u{27EA}', AtomKind::Open),
    ("rAngle", '\u{27EB}', AtomKind::Close),
    ("lParen", '\u{2985}', AtomKind::Open),
    ("rParen", '\u{2986}', AtomKind::Close),
    ("lbag", '\u{27C5}', AtomKind::Open),
    ("rbag", '\u{27C6}', AtomKind::Close),
    ("Lbag", '\u{27C5}', AtomKind::Open),
    ("Rbag", '\u{27C6}', AtomKind::Close),
    ("llparenthesis", '\u{2987}', AtomKind::Open),
    ("rrparenthesis", '\u{2988}', AtomKind::Close),
    ("Vvert", '\u{2980}', AtomKind::Ord),
    ("VERT", '\u{2980}', AtomKind::Ord),
    ("lvvert", '\u{2980}', AtomKind::Open),
    ("rvvert", '\u{2980}', AtomKind::Close),

    // ── Dots & primes ──
    ("iddots", '\u{22F0}', AtomKind::Ord),
    ("adots", '\u{22F0}', AtomKind::Ord),
    ("udots", '\u{22F0}', AtomKind::Ord),
    ("dprime", '\u{2033}', AtomKind::Ord),
    ("trprime", '\u{2034}', AtomKind::Ord),
    ("qprime", '\u{2057}', AtomKind::Ord),
    ("backdprime", '\u{2036}', AtomKind::Ord),
    ("backtrprime", '\u{2037}', AtomKind::Ord),

    // ── Double-struck digits & extra double-struck letters ──
    ("bbzero", '\u{1D7D8}', AtomKind::Ord),
    ("bbone", '\u{1D7D9}', AtomKind::Ord),
    ("bbtwo", '\u{1D7DA}', AtomKind::Ord),
    ("bbthree", '\u{1D7DB}', AtomKind::Ord),
    ("bbfour", '\u{1D7DC}', AtomKind::Ord),
    ("bbfive", '\u{1D7DD}', AtomKind::Ord),
    ("bbsix", '\u{1D7DE}', AtomKind::Ord),
    ("bbseven", '\u{1D7DF}', AtomKind::Ord),
    ("bbeight", '\u{1D7E0}', AtomKind::Ord),
    ("bbnine", '\u{1D7E1}', AtomKind::Ord),
    ("indicator", '\u{1D7D9}', AtomKind::Ord),
    ("One", '\u{1D7D9}', AtomKind::Ord),
    ("bbsum", '\u{2140}', AtomKind::Op),
    ("bbGamma", '\u{213E}', AtomKind::Ord),
    ("bbPi", '\u{213F}', AtomKind::Ord),
    ("bbgamma", '\u{213D}', AtomKind::Ord),
    ("bbpi", '\u{213C}', AtomKind::Ord),

    // ── Miscellaneous standard LaTeX / wasysym / textcomp symbols ──
    ("diameter", '\u{2300}', AtomKind::Ord),
    ("invdiameter", '\u{2349}', AtomKind::Ord),
    ("lambdabar", '\u{019B}', AtomKind::Ord),
    ("dbar", '\u{0111}', AtomKind::Ord),
    ("varspadesuit", '\u{2664}', AtomKind::Ord),
    ("varheartsuit", '\u{2661}', AtomKind::Ord),
    ("vardiamondsuit", '\u{2662}', AtomKind::Ord),
    ("varclubsuit", '\u{2667}', AtomKind::Ord),
    ("permil", '\u{2030}', AtomKind::Ord),
    ("perthousand", '\u{2030}', AtomKind::Ord),
    ("textperthousand", '\u{2030}', AtomKind::Ord),
    ("euro", '\u{20AC}', AtomKind::Ord),
    ("texteuro", '\u{20AC}', AtomKind::Ord),
    ("cent", '\u{00A2}', AtomKind::Ord),
    ("mathcent", '\u{00A2}', AtomKind::Ord),
    ("micro", '\u{00B5}', AtomKind::Ord),
    ("textmu", '\u{00B5}', AtomKind::Ord),
    ("celsius", '\u{2103}', AtomKind::Ord),
    ("textcelsius", '\u{2103}', AtomKind::Ord),
    ("pentagon", '\u{2B20}', AtomKind::Ord),
    ("hexagon", '\u{2B21}', AtomKind::Ord),
    ("varhexagon", '\u{2B22}', AtomKind::Ord),
    ("trapezium", '\u{23E2}', AtomKind::Ord),
    ("sun", '\u{2609}', AtomKind::Ord),
    ("mercury", '\u{263F}', AtomKind::Ord),
    ("venus", '\u{2640}', AtomKind::Ord),
    ("earth", '\u{2641}', AtomKind::Ord),
    ("mars", '\u{2642}', AtomKind::Ord),
    ("jupiter", '\u{2643}', AtomKind::Ord),
    ("saturn", '\u{2644}', AtomKind::Ord),
    ("uranus", '\u{2645}', AtomKind::Ord),
    ("neptune", '\u{2646}', AtomKind::Ord),
    ("pluto", '\u{2647}', AtomKind::Ord),
    ("frownie", '\u{2639}', AtomKind::Ord),
    ("smiley", '\u{263A}', AtomKind::Ord),
    ("blacksmiley", '\u{263B}', AtomKind::Ord),
    ("invnot", '\u{2310}', AtomKind::Ord),
    ("turnednot", '\u{2319}', AtomKind::Ord),
    ("Numero", '\u{2116}', AtomKind::Ord),
    ("numero", '\u{2116}', AtomKind::Ord),
    ("textnumero", '\u{2116}', AtomKind::Ord),
    ("trademark", '\u{2122}', AtomKind::Ord),
    ("texttrademark", '\u{2122}', AtomKind::Ord),
    ("thorn", '\u{00FE}', AtomKind::Ord),
    ("Thorn", '\u{00DE}', AtomKind::Ord),
    ("dh", '\u{00F0}', AtomKind::Ord),
    ("DH", '\u{00D0}', AtomKind::Ord),
    ("L", '\u{0141}', AtomKind::Ord),
    ("l", '\u{0142}', AtomKind::Ord),
    ("SS", '\u{1E9E}', AtomKind::Ord),
];

/// Returns the lazily initialized built-in fallback macro registry.
pub fn builtin_macros() -> &'static MacroRegistry {
    static BUILTINS: OnceLock<MacroRegistry> = OnceLock::new();
    BUILTINS.get_or_init(|| {
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(PURE_LATEX_MACROS);

        for &(name, ch, kind) in STIX_SYMBOLS {
            let body = build_stix_macro_body(ch, kind);
            reg.set(MacroDef {
                name: name.to_string(),
                num_args: 0,
                default_arg: None,
                body,
            });
        }

        // `\nindep` uses `\centernot` so the slash lands dead-center across `\Perp`.
        reg.set(MacroDef {
            name: "nindep".to_string(),
            num_args: 0,
            default_arg: None,
            body: r"\mathrel{\centernot{\Perp}}".to_string(),
        });

        reg
    })
}

/// Expand a formula using user macros (highest precedence), inline definitions inside `raw_tex`,
/// and built-in missing LaTeX symbols (lowest precedence).
pub fn expand_formula(user_macros: &MacroRegistry, raw_tex: &str) -> String {
    let expanded = user_macros.expand_formula_with_fallback(raw_tex, builtin_macros());
    if expanded.contains(r"\mathbb{") {
        let rewritten = rewrite_bb_digits(&expanded);
        if rewritten.contains(r"\bb") {
            return user_macros.expand_formula_with_fallback(&rewritten, builtin_macros());
        }
        return rewritten;
    }
    expanded
}

/// Rewrite `\mathbb{0}`..`\mathbb{9}` (including expansions from `\mathds{1}`, `\mathbbm{1}`,
/// `\bbold{1}`) into `\bbzero`..`\bbnine`.
fn rewrite_bb_digits(s: &str) -> String {
    const DIGIT_MACROS: [&str; 10] = [
        r"\bbzero",
        r"\bbone",
        r"\bbtwo",
        r"\bbthree",
        r"\bbfour",
        r"\bbfive",
        r"\bbsix",
        r"\bbseven",
        r"\bbeight",
        r"\bbnine",
    ];
    let needle = r"\mathbb{";
    if !s.contains(needle) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while let Some(pos) = rest.find(needle) {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + needle.len()..];
        let bytes = after.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_digit() && bytes[1] == b'}' {
            let idx = (bytes[0] - b'0') as usize;
            out.push_str(DIGIT_MACROS[idx]);
            rest = &after[2..];
        } else {
            out.push_str(needle);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Mirror `ratex-layout`'s `missing_glyph_width_em` so our `\kern` adjustment produces
/// exact advance widths matching STIX glyph metrics.
fn ratex_missing_glyph_base_width(ch: char) -> f64 {
    match ch as u32 {
        0x3040..=0x30FF
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xAC00..=0xD7AF
        | 0xFF01..=0xFF60
        | 0xFFE0..=0xFFEE
        | 0x1F000..=0x1FAFF
        | 0x2700..=0x27BF
        | 0x2600..=0x26FF
        | 0x2B00..=0x2BFF => 1.0,
        _ => 0.5,
    }
}

fn build_stix_macro_body(ch: char, kind: AtomKind) -> String {
    let ch_hex = format!(r#"\char"{:X}"#, ch as u32);
    let (adv, height, depth) = measure_stix_em(ch).unwrap_or((0.75, 0.68, 0.0));
    let base_w = ratex_missing_glyph_base_width(ch);
    let extra_w = adv - base_w;

    let mut inner = format!(r"\text{{{ch_hex}}}");
    // Invisible zero-width rule gives exact height/depth for hats, bars, superscripts, and `\left|...\right|`.
    if height > 0.431 || depth > 0.01 {
        let total_h = (height + depth).max(0.431);
        if depth > 0.01 {
            inner.push_str(&format!(r"\rule[-{depth:.3}em]{{0pt}}{{{total_h:.3}em}}"));
        } else {
            inner.push_str(&format!(r"\rule{{0pt}}{{{total_h:.3}em}}"));
        }
    }
    if extra_w.abs() > 0.01 {
        inner.push_str(&format!(r"\kern{{{extra_w:.3}em}}"));
    }

    let math_body = if matches!(kind, AtomKind::Op) {
        // Scale display-style big operators & extended integrals to match KaTeX `\int` / `\sum`.
        format!(
            r"\mathop{{\mathchoice{{\Large {inner}}}{{{inner}}}{{{inner}}}{{{inner}}}}}"
        )
    } else {
        format!(r"{}{{{inner}}}", kind.wrapper())
    };
    format!(r"\TextOrMath{{{ch_hex}}}{{{math_body}}}")
}

/// Returns `true` for CJK, Hangul, Kana, fullwidth, or supplementary emoji codepoints that
/// should remain on RaTeX's / CoreText's CJK & Emoji fallback path.
fn is_cjk_or_emoji(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3000..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FAF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x1F000..=0x1FAFF
    )
}

#[cfg(target_os = "macos")]
fn prefer_stix_general(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x00A0..=0x024F // Latin-1 Supplement & Extended-A/B
            | 0x0370..=0x03FF // Greek & Coptic (including archaic & upright Greek)
            | 0x0400..=0x04FF // Cyrillic (including Ш / Sha)
            | 0x1E00..=0x1EFF // Latin Extended Additional (ẞ, etc.)
    )
}

#[cfg(target_os = "macos")]
fn measure_stix_em(ch: char) -> Option<(f64, f64, f64)> {
    mac_stix::measure_em(ch)
}

#[cfg(not(target_os = "macos"))]
fn measure_stix_em(_ch: char) -> Option<(f64, f64, f64)> {
    None
}

/// Extract non-KaTeX glyphs that STIX serif fonts cover out of `display_list` so `ratex-render`
/// won't draw them in a mismatched sans-serif fallback font.
#[cfg(target_os = "macos")]
pub fn extract_stix_glyph_overlays(display_list: &mut DisplayList) -> Vec<StixGlyphOverlay> {
    let mut overlays = Vec::new();
    let mut kept = Vec::with_capacity(display_list.items.len());
    let old_items = std::mem::take(&mut display_list.items);

    for item in old_items {
        if let DisplayItem::GlyphPath {
            x,
            y,
            scale,
            ref font,
            char_code,
            color,
        } = item
        {
            if let Some(ch) = char::from_u32(char_code) {
                if !is_cjk_or_emoji(ch) {
                    let font_id = FontId::parse(font).unwrap_or(FontId::MainRegular);
                    let bold = matches!(
                        font_id,
                        FontId::MainBold
                            | FontId::MainBoldItalic
                            | FontId::MathBoldItalic
                            | FontId::FrakturBold
                            | FontId::SansSerifBold
                    );
                    if mac_stix::should_intercept_glyph(font_id, char_code, ch, bold) {
                        overlays.push(StixGlyphOverlay {
                            x,
                            y,
                            scale,
                            ch,
                            bold,
                            color,
                        });
                        continue;
                    }
                }
            }
        }
        kept.push(item);
    }

    display_list.items = kept;
    overlays
}

#[cfg(not(target_os = "macos"))]
pub fn extract_stix_glyph_overlays(_display_list: &mut DisplayList) -> Vec<StixGlyphOverlay> {
    Vec::new()
}

/// Composite extracted STIX serif glyphs onto an unmultiplied RGBA image buffer produced by `ratex-render`.
#[cfg(target_os = "macos")]
pub fn composite_stix_glyphs(
    rgba: &mut [u8],
    width: u32,
    height: u32,
    em_px: f32,
    pad_px: f32,
    overlays: &[StixGlyphOverlay],
) {
    if overlays.is_empty() || width == 0 || height == 0 {
        return;
    }
    mac_stix::composite_overlays(rgba, width, height, em_px, pad_px, overlays);
}

#[cfg(not(target_os = "macos"))]
pub fn composite_stix_glyphs(
    _rgba: &mut [u8],
    _width: u32,
    _height: u32,
    _em_px: f32,
    _pad_px: f32,
    _overlays: &[StixGlyphOverlay],
) {
}

/// Draw a single missing math/Cyrillic/Greek glyph directly into a CoreGraphics PDF context
/// using STIX serif fonts. Returns `true` if drawn.
#[cfg(target_os = "macos")]
pub unsafe fn draw_stix_fallback_glyph(
    cg_ctx: *mut std::ffi::c_void,
    ch: char,
    size_pt: f64,
    bold: bool,
    px: f64,
    py_cg: f64,
    color_rgba: (f64, f64, f64, f64),
) -> bool {
    if is_cjk_or_emoji(ch) {
        return false;
    }
    unsafe { mac_stix::draw_glyph(cg_ctx, ch, size_pt, bold, px, py_cg, color_rgba) }
}

#[cfg(target_os = "macos")]
mod mac_stix {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;

    use ratex_font::{katex_ttf_glyph_char, FontId};

    use super::{prefer_stix_general, StixGlyphOverlay};

    type CFDataRef = *const c_void;
    type CGDataProviderRef = *mut c_void;
    type CGFontRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGContextRef = *mut c_void;
    type CTFontRef = *const c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    const K_CT_FONT_ORIENTATION_HORIZONTAL: u32 = 1;

    const STIX_GENERAL_PATH: &str = "/System/Library/Fonts/Supplemental/STIXGeneral.otf";
    const STIX_GENERAL_BOLD_PATH: &str = "/System/Library/Fonts/Supplemental/STIXGeneralBol.otf";
    const STIX_TWO_MATH_PATH: &str = "/System/Library/Fonts/Supplemental/STIXTwoMath.otf";

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreate(alloc: *const c_void, bytes: *const u8, length: isize) -> CFDataRef;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGDataProviderCreateWithCFData(data: CFDataRef) -> CGDataProviderRef;
        fn CGDataProviderCreateWithData(
            info: *mut c_void,
            data: *const c_void,
            size: usize,
            release_data: Option<unsafe extern "C" fn(*mut c_void, *const c_void, usize)>,
        ) -> CGDataProviderRef;
        fn CGDataProviderRelease(provider: CGDataProviderRef);
        fn CGFontCreateWithDataProvider(provider: CGDataProviderRef) -> CGFontRef;
        fn CGFontRelease(font: CGFontRef);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGContextRelease(ctx: CGContextRef);
        fn CGContextSetRGBFillColor(ctx: CGContextRef, r: f64, g: f64, b: f64, a: f64);
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        fn CTFontCreateWithGraphicsFont(
            graphics_font: CGFontRef,
            size: f64,
            matrix: *const c_void,
            attributes: *const c_void,
        ) -> CTFontRef;
        fn CTFontGetGlyphsForCharacters(
            font: CTFontRef,
            characters: *const u16,
            glyphs: *mut u16,
            count: isize,
        ) -> bool;
        fn CTFontGetAdvancesForGlyphs(
            font: CTFontRef,
            orientation: u32,
            glyphs: *const u16,
            advances: *mut CGSize,
            count: isize,
        ) -> f64;
        fn CTFontGetBoundingRectsForGlyphs(
            font: CTFontRef,
            orientation: u32,
            glyphs: *const u16,
            bounding_rects: *mut CGRect,
            count: isize,
        ) -> CGRect;
        fn CTFontDrawGlyphs(
            font: CTFontRef,
            glyphs: *const u16,
            positions: *const CGPoint,
            count: usize,
            context: CGContextRef,
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    enum StixFace {
        General,
        GeneralBold,
        Math,
    }

    struct StixFontCache {
        stix_cg: HashMap<StixFace, Option<CGFontRef>>,
        stix_ct: HashMap<(StixFace, u32), CTFontRef>,
        katex_cg: HashMap<FontId, Option<CGFontRef>>,
        katex_ct: HashMap<FontId, Option<CTFontRef>>,
    }

    impl StixFontCache {
        fn new() -> Self {
            Self {
                stix_cg: HashMap::new(),
                stix_ct: HashMap::new(),
                katex_cg: HashMap::new(),
                katex_ct: HashMap::new(),
            }
        }

        fn stix_cg(&mut self, face: StixFace) -> Option<CGFontRef> {
            if let Some(&cached) = self.stix_cg.get(&face) {
                return cached;
            }
            let path = match face {
                StixFace::General => STIX_GENERAL_PATH,
                StixFace::GeneralBold => STIX_GENERAL_BOLD_PATH,
                StixFace::Math => STIX_TWO_MATH_PATH,
            };
            let font_opt = std::fs::read(path).ok().and_then(|bytes| unsafe {
                let cf = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
                if cf.is_null() {
                    return None;
                }
                let prov = CGDataProviderCreateWithCFData(cf);
                CFRelease(cf);
                if prov.is_null() {
                    return None;
                }
                let cg = CGFontCreateWithDataProvider(prov);
                CGDataProviderRelease(prov);
                if cg.is_null() { None } else { Some(cg) }
            });
            self.stix_cg.insert(face, font_opt);
            font_opt
        }

        fn stix_ct(&mut self, face: StixFace, size_pt: f64) -> Option<CTFontRef> {
            let size_key = (size_pt.max(0.1) * 100.0).round() as u32;
            if let Some(&cached) = self.stix_ct.get(&(face, size_key)) {
                return Some(cached);
            }
            let cg = self.stix_cg(face)?;
            let ct = unsafe {
                CTFontCreateWithGraphicsFont(
                    cg,
                    size_key as f64 / 100.0,
                    std::ptr::null(),
                    std::ptr::null(),
                )
            };
            if ct.is_null() {
                return None;
            }
            self.stix_ct.insert((face, size_key), ct);
            Some(ct)
        }

        fn katex_ct_probe(&mut self, font_id: FontId) -> Option<CTFontRef> {
            if let Some(&cached) = self.katex_ct.get(&font_id) {
                return cached;
            }
            let cg = if let Some(&c) = self.katex_cg.get(&font_id) {
                c
            } else {
                let loaded = katex_ttf_filename(font_id)
                    .and_then(ratex_katex_fonts::ttf_bytes)
                    .and_then(|bytes| unsafe {
                        let prov = match bytes {
                            std::borrow::Cow::Borrowed(static_bytes) => {
                                CGDataProviderCreateWithData(
                                    std::ptr::null_mut(),
                                    static_bytes.as_ptr() as *const c_void,
                                    static_bytes.len(),
                                    None,
                                )
                            }
                            std::borrow::Cow::Owned(owned) => {
                                let cf = CFDataCreate(
                                    std::ptr::null(),
                                    owned.as_ptr(),
                                    owned.len() as isize,
                                );
                                if cf.is_null() {
                                    return None;
                                }
                                let p = CGDataProviderCreateWithCFData(cf);
                                CFRelease(cf);
                                p
                            }
                        };
                        if prov.is_null() {
                            return None;
                        }
                        let cg = CGFontCreateWithDataProvider(prov);
                        CGDataProviderRelease(prov);
                        if cg.is_null() { None } else { Some(cg) }
                    });
                self.katex_cg.insert(font_id, loaded);
                loaded
            }?;
            let ct = unsafe {
                CTFontCreateWithGraphicsFont(cg, 16.0, std::ptr::null(), std::ptr::null())
            };
            let res = if ct.is_null() { None } else { Some(ct) };
            self.katex_ct.insert(font_id, res);
            res
        }

        fn katex_has_glyph(&mut self, font_id: FontId, ch: char) -> bool {
            let Some(ct) = self.katex_ct_probe(font_id) else {
                return false;
            };
            let mut utf16 = [0u16; 2];
            let n = ch.encode_utf16(&mut utf16).len();
            let mut glyphs = [0u16; 2];
            unsafe {
                CTFontGetGlyphsForCharacters(ct, utf16.as_ptr(), glyphs.as_mut_ptr(), n as isize)
                    && glyphs[0] != 0
            }
        }

        fn pick_stix(&mut self, ch: char, size_pt: f64, bold: bool) -> Option<(CTFontRef, u16)> {
            let order: [StixFace; 2] = if prefer_stix_general(ch) {
                if bold {
                    [StixFace::GeneralBold, StixFace::Math]
                } else {
                    [StixFace::General, StixFace::Math]
                }
            } else {
                [StixFace::Math, StixFace::General]
            };

            let mut utf16 = [0u16; 2];
            let n = ch.encode_utf16(&mut utf16).len();
            for face in order {
                let Some(ct) = self.stix_ct(face, size_pt) else {
                    continue;
                };
                let mut glyphs = [0u16; 2];
                let ok = unsafe {
                    CTFontGetGlyphsForCharacters(ct, utf16.as_ptr(), glyphs.as_mut_ptr(), n as isize)
                        && glyphs[0] != 0
                };
                if ok {
                    return Some((ct, glyphs[0]));
                }
            }
            None
        }
    }

    impl Drop for StixFontCache {
        fn drop(&mut self) {
            unsafe {
                for (_, ct) in self.stix_ct.drain() {
                    if !ct.is_null() {
                        CFRelease(ct);
                    }
                }
                for (_, cg_opt) in self.stix_cg.drain() {
                    if let Some(cg) = cg_opt {
                        CGFontRelease(cg);
                    }
                }
                for (_, ct_opt) in self.katex_ct.drain() {
                    if let Some(ct) = ct_opt {
                        CFRelease(ct);
                    }
                }
                for (_, cg_opt) in self.katex_cg.drain() {
                    if let Some(cg) = cg_opt {
                        CGFontRelease(cg);
                    }
                }
            }
        }
    }

    thread_local! {
        static CACHE: RefCell<StixFontCache> = RefCell::new(StixFontCache::new());
    }

    fn katex_ttf_filename(font_id: FontId) -> Option<&'static str> {
        match font_id {
            FontId::MainRegular => Some("KaTeX_Main-Regular.ttf"),
            FontId::MainBold => Some("KaTeX_Main-Bold.ttf"),
            FontId::MainItalic => Some("KaTeX_Main-Italic.ttf"),
            FontId::MainBoldItalic => Some("KaTeX_Main-BoldItalic.ttf"),
            FontId::MathItalic => Some("KaTeX_Math-Italic.ttf"),
            FontId::MathBoldItalic => Some("KaTeX_Math-BoldItalic.ttf"),
            FontId::AmsRegular => Some("KaTeX_AMS-Regular.ttf"),
            FontId::CaligraphicRegular => Some("KaTeX_Caligraphic-Regular.ttf"),
            FontId::FrakturRegular => Some("KaTeX_Fraktur-Regular.ttf"),
            FontId::FrakturBold => Some("KaTeX_Fraktur-Bold.ttf"),
            FontId::SansSerifRegular => Some("KaTeX_SansSerif-Regular.ttf"),
            FontId::SansSerifBold => Some("KaTeX_SansSerif-Bold.ttf"),
            FontId::SansSerifItalic => Some("KaTeX_SansSerif-Italic.ttf"),
            FontId::ScriptRegular => Some("KaTeX_Script-Regular.ttf"),
            FontId::TypewriterRegular => Some("KaTeX_Typewriter-Regular.ttf"),
            FontId::Size1Regular => Some("KaTeX_Size1-Regular.ttf"),
            FontId::Size2Regular => Some("KaTeX_Size2-Regular.ttf"),
            FontId::Size3Regular => Some("KaTeX_Size3-Regular.ttf"),
            FontId::Size4Regular => Some("KaTeX_Size4-Regular.ttf"),
            FontId::CjkRegular | FontId::CjkFallback | FontId::EmojiFallback => None,
        }
    }

    pub fn should_intercept_glyph(font_id: FontId, char_code: u32, ch: char, bold: bool) -> bool {
        if char_code <= 0x7F {
            return false;
        }
        CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let mapped = katex_ttf_glyph_char(font_id, char_code);
            if cache.katex_has_glyph(font_id, mapped) {
                return false;
            }
            if font_id != FontId::MainRegular && cache.katex_has_glyph(FontId::MainRegular, ch) {
                return false;
            }
            cache.pick_stix(ch, 16.0, bold).is_some()
        })
    }

    pub fn measure_em(ch: char) -> Option<(f64, f64, f64)> {
        CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let (ct, glyph) = cache.pick_stix(ch, 100.0, false)?;
            let mut adv_sz = CGSize {
                width: 0.0,
                height: 0.0,
            };
            let adv = unsafe {
                CTFontGetAdvancesForGlyphs(
                    ct,
                    K_CT_FONT_ORIENTATION_HORIZONTAL,
                    &glyph,
                    &mut adv_sz,
                    1,
                )
            } / 100.0;
            let mut rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 0.0,
                    height: 0.0,
                },
            };
            let bbox = unsafe {
                CTFontGetBoundingRectsForGlyphs(
                    ct,
                    K_CT_FONT_ORIENTATION_HORIZONTAL,
                    &glyph,
                    &mut rect,
                    1,
                )
            };
            let min_y = bbox.origin.y / 100.0;
            let max_y = (bbox.origin.y + bbox.size.height) / 100.0;
            let height = max_y.max(0.0);
            let depth = (-min_y).max(0.0);
            let width = adv.max((bbox.origin.x + bbox.size.width) / 100.0).max(0.05);
            Some((width, height, depth))
        })
    }

    pub fn composite_overlays(
        rgba: &mut [u8],
        width: u32,
        height: u32,
        em_px: f32,
        pad_px: f32,
        overlays: &[StixGlyphOverlay],
    ) {
        let w = width as usize;
        let h = height as usize;
        let expected_len = w.saturating_mul(h).saturating_mul(4);
        if rgba.len() < expected_len {
            return;
        }
        let mut overlay_buf = vec![0u8; expected_len];

        unsafe {
            let cs = CGColorSpaceCreateDeviceRGB();
            if cs.is_null() {
                return;
            }
            let cg = CGBitmapContextCreate(
                overlay_buf.as_mut_ptr() as *mut c_void,
                w,
                h,
                8,
                w * 4,
                cs,
                K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
            );
            CGColorSpaceRelease(cs);
            if cg.is_null() {
                return;
            }

            CACHE.with(|cell| {
                let mut cache = cell.borrow_mut();
                for ov in overlays {
                    let size_px = (ov.scale * em_px as f64).max(1.0);
                    let Some((ct, glyph)) = cache.pick_stix(ov.ch, size_px, ov.bold) else {
                        continue;
                    };
                    let px = ov.x * em_px as f64 + pad_px as f64;
                    let py_cg = h as f64 - (ov.y * em_px as f64 + pad_px as f64);
                    CGContextSetRGBFillColor(
                        cg,
                        ov.color.r as f64,
                        ov.color.g as f64,
                        ov.color.b as f64,
                        ov.color.a as f64,
                    );
                    let pos = CGPoint { x: px, y: py_cg };
                    CTFontDrawGlyphs(ct, &glyph, &pos, 1, cg);
                }
            });

            CGContextRelease(cg);
        }

        // Alpha-over composite premultiplied overlay pixels onto unmultiplied destination RGBA.
        for (dst, src) in rgba[..expected_len]
            .chunks_exact_mut(4)
            .zip(overlay_buf.chunks_exact(4))
        {
            let sa = src[3] as f32 / 255.0;
            if sa <= 0.0 {
                continue;
            }
            let da = dst[3] as f32 / 255.0;
            let out_a = sa + da * (1.0 - sa);
            if out_a <= 0.0 {
                continue;
            }
            for c in 0..3 {
                let sp = src[c] as f32 / 255.0; // premultiplied
                let dp = (dst[c] as f32 / 255.0) * da;
                let out_p = sp + dp * (1.0 - sa);
                dst[c] = ((out_p / out_a).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            dst[3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }

    pub unsafe fn draw_glyph(
        cg_ctx: *mut c_void,
        ch: char,
        size_pt: f64,
        bold: bool,
        px: f64,
        py_cg: f64,
        color_rgba: (f64, f64, f64, f64),
    ) -> bool {
        CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            let Some((ct, glyph)) = cache.pick_stix(ch, size_pt, bold) else {
                return false;
            };
            unsafe {
                CGContextSetRGBFillColor(
                    cg_ctx,
                    color_rgba.0,
                    color_rgba.1,
                    color_rgba.2,
                    color_rgba.3,
                );
                let pos = CGPoint { x: px, y: py_cg };
                CTFontDrawGlyphs(ct, &glyph, &pos, 1, cg_ctx);
            }
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratex_layout::{layout, to_display_list, validate_layout, LayoutOptions};
    use ratex_parser::parse;
    use ratex_types::{Color, MathStyle};

    #[test]
    fn sha_and_bsd_formula_parse_layout_and_use_stix() {
        let mut user = MacroRegistry::new();
        user.load_tex_str(crate::macros::DEFAULT_MACROS_TEX);

        let formulas = [
            r"\Sha",
            r"\Sha(E/\Q)",
            r"\lim_{s \to 1} \frac{L(E, s)}{(s-1)^r} = \frac{\Omega_E \cdot R_E \cdot \lvert\Sha(E/\Q)\rvert \cdot \prod_p c_p}{(\lvert E(\Q)_{\tors}\rvert)^2}",
            r"0 \to E(K)/mE(K) \to \Sel^{(m)}(E/K) \to \Sha(E/K)[m] \to 0",
            r"\widehat{\Sha} \quad \Sha^1(K, E) \quad \text{\Sha}",
        ];

        for tex in formulas {
            let expanded = expand_formula(&user, tex);
            let nodes = parse(&expanded)
                .unwrap_or_else(|e| panic!("parse failed for {tex} (expanded={expanded}): {e}"));
            let lbox = layout(
                &nodes,
                &LayoutOptions::default()
                    .with_style(MathStyle::Display)
                    .with_color(Color::BLACK),
            );
            validate_layout(&lbox).unwrap_or_else(|e| panic!("layout invalid for {tex}: {e}"));
            let mut dl = to_display_list(&lbox);
            let overlays = extract_stix_glyph_overlays(&mut dl);
            if cfg!(target_os = "macos") {
                assert!(
                    !overlays.is_empty(),
                    "expected STIX overlay for Sha in formula: {tex}"
                );
                assert!(overlays.iter().all(|o| o.ch == '\u{0428}'));
            }
        }
    }

    #[test]
    fn all_builtin_symbols_parse_and_layout() {
        let user = MacroRegistry::new();
        for def in builtin_macros().iter() {
            let sample = match def.num_args {
                0 => format!(r"\{}", def.name),
                1 => format!(r"\{}{{x}}", def.name),
                _ => format!(r"\{}{{x}}", def.name),
            };
            let expanded = expand_formula(&user, &sample);
            let nodes = parse(&expanded)
                .unwrap_or_else(|e| panic!("failed to parse {sample} -> {expanded}: {e}"));
            let lbox = layout(
                &nodes,
                &LayoutOptions::default()
                    .with_style(MathStyle::Display)
                    .with_color(Color::BLACK),
            );
            validate_layout(&lbox)
                .unwrap_or_else(|e| panic!("invalid layout for {sample} -> {expanded}: {e}"));
        }
    }

    #[test]
    fn user_macros_override_builtins() {
        let mut user = MacroRegistry::new();
        user.load_tex_str(r"\renewcommand{\Sha}{\operatorname{III}}");
        let expanded = expand_formula(&user, r"\Sha(E/\mathbb{Q})");
        assert_eq!(expanded, r"\operatorname{III}(E/\mathbb{Q})");

        let inline_expanded =
            expand_formula(&MacroRegistry::new(), r"\newcommand{\Sha}{S} \Sha(E)");
        assert_eq!(inline_expanded, r"S(E)");
    }

    #[test]
    fn bb_digits_and_mathds_expand_cleanly() {
        let user = MacroRegistry::new();
        for sample in [r"\mathbb{1}", r"\mathds{1}", r"\mathbbm{0}", r"\bbold{1}"] {
            let expanded = expand_formula(&user, sample);
            let nodes = parse(&expanded)
                .unwrap_or_else(|e| panic!("failed to parse {sample} -> {expanded}: {e}"));
            let lbox = layout(
                &nodes,
                &LayoutOptions::default()
                    .with_style(MathStyle::Text)
                    .with_color(Color::BLACK),
            );
            validate_layout(&lbox).unwrap();
            let mut dl = to_display_list(&lbox);
            let overlays = extract_stix_glyph_overlays(&mut dl);
            if cfg!(target_os = "macos") {
                assert!(
                    !overlays.is_empty(),
                    "expected STIX double-struck digit overlay for {sample}"
                );
            }
        }
    }

    #[test]
    fn builtins_do_not_shadow_existing_ratex_symbols_or_commands() {
        // Guard against accidentally shadowing standard LaTeX / RaTeX builtins.
        let forbidden = [
            "div", "ch", "sh", "tg", "ctg", "th", "cth", "Re", "Im", "S", "P", "H", "O", "o", "c",
            "r", "u", "v", "d", "t", "i", "j", "red", "blue", "green", "gray", "orange", "pink",
            "purple", "set", "Set", "mathbb", "mathcal", "mathfrak", "mathrm", "mathbf", "mathit",
        ];
        let builtins = builtin_macros();
        for name in forbidden {
            assert!(
                builtins.iter().all(|m| m.name != name),
                "builtin macro \\{name} would shadow an existing RaTeX command"
            );
        }
    }

    fn render_formula_rgba(
        user: &MacroRegistry,
        tex: &str,
        font_size: f32,
        pad: f32,
        dpr: f32,
        dark_bg: bool,
    ) -> (u32, u32, Vec<u8>) {
        use std::io::Cursor;
        let expanded = expand_formula(user, tex);
        let nodes = parse(&expanded)
            .unwrap_or_else(|e| panic!("parse failed for {tex} -> {expanded}: {e}"));
        let ink = if dark_bg {
            Color::new(0.92, 0.93, 0.96, 1.0)
        } else {
            Color::new(0.10, 0.11, 0.14, 1.0)
        };
        let lbox = layout(
            &nodes,
            &LayoutOptions::default()
                .with_style(MathStyle::Display)
                .with_color(ink),
        );
        validate_layout(&lbox).unwrap();
        let mut dl = to_display_list(&lbox);
        let overlays = extract_stix_glyph_overlays(&mut dl);
        let png_bytes = ratex_render::render_to_png(
            &dl,
            &ratex_render::RenderOptions {
                font_size,
                padding: pad,
                background_color: Color::new(0.0, 0.0, 0.0, 0.0),
                font_dir: String::new(),
                device_pixel_ratio: dpr,
            },
        )
        .unwrap();
        let mut decoder = png::Decoder::new(Cursor::new(&png_bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut buf).unwrap();
        let mut rgba = buf[..info.buffer_size()].to_vec();
        if info.color_type == png::ColorType::Rgb {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in rgba.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            rgba = out;
        }
        composite_stix_glyphs(
            &mut rgba,
            info.width,
            info.height,
            font_size * dpr,
            pad * dpr,
            &overlays,
        );
        (info.width, info.height, rgba)
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn all_stix_symbols_render_visible_pixels() {
        let user = MacroRegistry::new();
        for &(name, ch, _) in STIX_SYMBOLS {
            let tex = format!(r"\{name}");
            let (_w, _h, rgba) = render_formula_rgba(&user, &tex, 18.0, 2.0, 2.0, false);
            let ink_px = rgba.chunks_exact(4).filter(|p| p[3] > 20).count();
            assert!(
                ink_px > 5,
                "symbol \\{name} (U+{:04X}) rendered too few visible pixels ({ink_px})",
                ch as u32
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn export_visual_preview_png_and_pdf() {
        let dir = std::path::PathBuf::from("/tmp/agy-scratch/math-symbols-preview");
        std::fs::create_dir_all(&dir).unwrap();
        let mut user = MacroRegistry::new();
        user.load_tex_str(crate::macros::DEFAULT_MACROS_TEX);

        let rows = [
            r"\lim_{s \to 1} \frac{L(E, s)}{(s-1)^r} = \frac{\Omega_E \cdot R_E \cdot \lvert\Sha(E/\Q)\rvert \cdot \prod_p c_p}{(\lvert E(\Q)_{\tors}\rvert)^2}",
            r"0 \to E(K)/mE(K) \to \Sel^{(m)}(E/K) \to \Sha(E/K)[m] \to 0",
            r"\Sha(E/\Q) \quad \widehat{\Sha} \quad \overline{\Sha} \quad \Sha^1(K, E) \quad \Sha_{E}[p^\infty] \quad \text{\Sha} \quad \boldsymbol{\Sha}",
            r"\CYRZH\;\CYRYA\;\CYRCH\;\CYRSHCH\;\Digamma\;\Koppa\;\koppa\;\Sampi\;\sampi\;\Stigma\;\stigma\;\upalpha\;\upbeta\;\upphi\;\upomega\;\uppartial",
            r"X \Perp Y \mid Z \quad X \nindep Y \quad A \Dashv B \quad A \dashV B \quad f \defeq g \quad x \measeq y \quad a \questeq b \quad \mathcal{A} \shuffle \mathcal{B} \quad P \invamp Q \quad \Yup \turnediota",
            r"\fint_a^b f(x)\dd x + \sumint_n g_n + \intclockwise_\gamma + \ointclockwise_C + \ointctrclockwise_C + \sqint_\Omega + \bigsqcap_i U_i + \biginterleave_j V_j + \bigtimes_k W_k",
            r"a \mapsfrom b \quad x \longmapsfrom y \quad A \Longmapsto B \quad A \Longmapsfrom B \quad f \longrightsquigarrow g \quad \lightning \quad \llangle u, v \rrangle \quad \lParen x \rParen \quad \lbag a, b \rbag \quad \Vvert x \Vvert",
            r"\mathbb{1}_A(x) + \mathds{1}_B(x) + \mathbbm{0} + \bbtwo + \bbsum + \bbGamma + \iddots + f\dprime + f\trprime + \boxslash + \boxbox + \obar + \diameter + \lambdabar + \permil + \varspadesuit + \varheartsuit + \pentagon + \hexagon + \sun + \mars + \venus",
        ];

        for (dark, fname) in [(false, "preview_light.png"), (true, "preview_dark.png")] {
            let rendered: Vec<(u32, u32, Vec<u8>)> = rows
                .iter()
                .map(|tex| render_formula_rgba(&user, tex, 19.0, 10.0, 2.0, dark))
                .collect();
            let canvas_w = rendered.iter().map(|r| r.0).max().unwrap_or(100) + 40;
            let gap = 16u32;
            let canvas_h: u32 = rendered.iter().map(|r| r.1 + gap).sum::<u32>() + 40;
            let bg: [u8; 4] = if dark {
                [26, 28, 35, 255]
            } else {
                [252, 252, 250, 255]
            };
            let mut canvas = vec![0u8; (canvas_w * canvas_h * 4) as usize];
            for p in canvas.chunks_exact_mut(4) {
                p.copy_from_slice(&bg);
            }
            let mut y_off = 20u32;
            for (rw, rh, rbuf) in &rendered {
                for y in 0..*rh {
                    for x in 0..*rw {
                        let si = ((y * rw + x) * 4) as usize;
                        let di = (((y_off + y) * canvas_w + 20 + x) * 4) as usize;
                        let a = rbuf[si + 3] as f32 / 255.0;
                        for c in 0..3 {
                            canvas[di + c] = (rbuf[si + c] as f32 * a
                                + canvas[di + c] as f32 * (1.0 - a))
                                .round() as u8;
                        }
                        canvas[di + 3] = 255;
                    }
                }
                y_off += rh + gap;
            }
            let out_path = dir.join(fname);
            let file = std::fs::File::create(&out_path).unwrap();
            let mut enc = png::Encoder::new(file, canvas_w, canvas_h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(&canvas).unwrap();
        }

        let mut md = String::from("# Math Symbols Preview (BSD & Rare Symbols)\n\n");
        for row in &rows {
            md.push_str(&format!("$$\n{row}\n$$\n\n"));
        }
        let doc = crate::document::Document::new(&md);
        let pdf_path = dir.join("preview.pdf");
        crate::pdf_export::export_markdown_to_pdf(
            &doc,
            None,
            None,
            &user,
            &pdf_path,
            &crate::pdf_export::PdfExportOptions::default(),
        )
        .unwrap();
    }
}
