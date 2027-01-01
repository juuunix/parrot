//! Turns the encoder's output into text pieces. Keeps several candidate texts and picks the likeliest at the end.
use crate::file::{File, BROKEN, MISFIT};
use crate::math::*;
use crate::Res;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// Frames whose odds are computed at once
const AHEAD: usize = 4;
/// Candidate texts kept at a time
const KEEP: usize = 4;
/// Most pieces written on one frame before moving on
const PER_FRAME: usize = 5;
/// The same for models that don't say how long a piece lasts
const PER_FRAME_PLAIN: usize = 3;
/// Stands for "no piece yet" before the text starts
const NONE: u32 = u32::MAX;
/// Writes nothing and moves on
const BLANK: u32 = 0;
/// Marks the end of a turn. Not text.
pub const TURN_END: u32 = 12;
/// Encoder frames the end-of-turn layers look at
const TURN_FRAMES: usize = 50;

/// A piece of text, and the 40 ms frame it was written on
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token { pub id: u32, pub frame: u32 }

/// Remembers the whole text so far. Only older models have it.
struct Memory { from_piece: Linear, from_state: Linear, out: Linear, share: f32 }

/// A second look at the last pieces. Only newer models have it.
struct Second { near: Vec<f32>, bias: Vec<f32>, into: Linear, back: Linear, share: f32 }

/// Judges whether the speaker has finished
struct TurnEnd { frame: Linear, place: Vec<f32>, weight: Linear, text: Linear, hidden: Linear, out: Linear }

pub struct Decoder {
    pieces: Vec<f32>, width: usize, context: usize, near: Vec<f32>,
    second: Option<Second>, memory: Option<Memory>, turn_end: Option<TurnEnd>,
    /// Added to the text state for each language. May be empty.
    language: Vec<Vec<f32>>,
    sound_in: Linear, text_in: Linear,
    /// For each language, the pieces it may write
    out: Vec<(Linear, Vec<u32>)>,
    length: Option<Linear>,
}

impl Memory {
    fn load(f: &File, width: usize) -> Res<Memory> {
        let mut from_piece = f.linear_of("decoder.lstm.weight_ih_l0", Some("decoder.lstm.bias_ih_l0"), width)?;
        let size = from_piece.outputs / 4;
        add(&mut from_piece.b, &f.values("decoder.lstm.bias_hh_l0", 4 * size)?);
        Ok(Memory {
            from_piece,
            from_state: f.linear_of("decoder.lstm.weight_hh_l0", None, size)?,
            out: f.linear_of("decoder.lstm_proj.weight", None, size)?,
            share: f.value("decoder.lstm_gate_m.g")?,
        })
    }
}

impl Second {
    fn load(f: &File, width: usize, reach: usize) -> Res<Second> {
        Ok(Second {
            near: turn(&f.values("decoder.conv2_dw.weight", width * reach)?, reach),
            bias: f.values("decoder.conv2_dw.bias", width)?,
            into: f.linear_to("decoder.conv2_in", width, width)?,
            back: f.linear_to("decoder.conv2_out", width / 2, width)?,
            share: f.value("decoder.conv2_gate.g")?,
        })
    }
}

impl TurnEnd {
    fn load(f: &File, sound_width: usize, width: usize) -> Res<TurnEnd> {
        let (frame, text) = (f.linear("eou_head.e.0", sound_width)?, f.linear("eou_head.d.0", width)?);
        let hidden = f.linear("eou_head.out.0", 2 * frame.outputs + text.outputs)?;
        Ok(TurnEnd {
            place: f.values("eou_head.pos", TURN_FRAMES * frame.outputs)?,
            weight: f.linear_to("eou_head.att", frame.outputs, 1)?,
            out: f.linear_to("eou_head.out.2", hidden.outputs, 1)?,
            frame, text, hidden,
        })
    }
}

/// The weights of `Decoder::look`, turned from output x input x place to place x group x input x output
fn near(f: &File, width: usize, places: usize) -> Res<Vec<f32>> {
    let raw = f.values("decoder.conv.weight", width * 4 * places)?;
    Ok((0..raw.len()).map(|i| {
        let (place, output, input) = (i / (width * 4), i / 16 % (width / 4) * 4 + i % 4, i % 16 / 4);
        raw[(output * 4 + input) * places + place]
    }).collect())
}

/// For each language, the layer that gives the odds of the pieces it may write, and those pieces.
/// The pieces come in blocks: one that every language shares, then one for each language. In some files the first language's block serves every language too.
fn outputs(f: &File, joint: usize, known: usize, owned: &[String]) -> Res<Vec<(Linear, Vec<u32>)>> {
    let all = f.linear("joiner.output_linear", joint)?;
    let (shared, block) = (f.number("shared")?, f.number("lang_size")?);
    let used = shared + owned.len() * block;
    if shared + block == 0 || used > all.outputs.min(known) || all.outputs > f.pieces.len() || all.b.is_empty() { return Err(MISFIT.into()); }
    let first_serves_all = f.numbers.get("first_block_all").is_none_or(|&v| v != 0);
    Ok((0..owned.len()).map(|k| {
        let mine: BTreeSet<char> = owned[k].chars().collect();
        let others: BTreeSet<char> = owned.iter().flat_map(|o| o.chars()).filter(|c| !mine.contains(c)).collect();
        let mut ids: Vec<usize> = (0..if first_serves_all || k == 0 { shared + block } else { shared }).collect();
        if k > 0 { ids.extend(shared + k * block..shared + (k + 1) * block); }
        ids.retain(|&i| !f.pieces[i].chars().any(|c| others.contains(&c)));
        let pick = |row: &[f32]| ids.iter().map(|&i| row[i]).collect::<Vec<f32>>();
        let layer = Linear { outputs: ids.len(), inputs: joint, w: all.w.chunks_exact(all.outputs).flat_map(pick).collect(), b: pick(&all.b) };
        (layer, ids.into_iter().map(|i| i as u32).collect())
    }).collect())
}

/// What the decoder knows after some text
struct State {
    /// The pieces that matter for what comes next: all of them with a memory, otherwise only the last few
    pieces: Vec<u32>,
    looks: Looks, hidden: Vec<f32>, cell: Vec<f32>, out: Vec<f32>,
    ahead: RefCell<Ahead>,
}

/// Odds of every piece and every length on a few frames from `from` on. Several frames cost about the same as one, and a text usually stays the same for a few.
#[derive(Default)]
struct Ahead { from: usize, count: usize, pieces: Vec<f32>, lengths: Vec<f32> }

/// States made so far. Different candidates often lead to the same one.
type Seen = HashMap<Vec<u32>, Rc<State>>;

/// What the pieces up to each of the last places give. One more piece adds one and drops the oldest.
type Looks = Vec<Rc<Vec<f32>>>;

impl Ahead {
    fn pieces(&self, at: usize) -> &[f32] { let n = self.pieces.len() / self.count; &self.pieces[(at - self.from) * n..][..n] }
    fn lengths(&self, at: usize) -> &[f32] { let n = self.lengths.len() / self.count; &self.lengths[(at - self.from) * n..][..n] }
}

#[derive(Clone)]
struct Text { state: Rc<State>, score: f32, tokens: Vec<Token>, behind: bool }

fn add_odds(a: f32, b: f32) -> f32 { a.max(b) + (1.0 + (a.min(b) - a.max(b)).exp()).ln() }

/// Adds a candidate. Two with the same text become one.
fn push(list: &mut Vec<Text>, text: Text) {
    match list.iter_mut().find(|o| o.tokens.len() == text.tokens.len() && o.tokens.iter().zip(&text.tokens).all(|(a, b)| a.id == b.id)) {
        Some(o) => o.score = add_odds(o.score, text.score),
        None => list.push(text),
    }
}

/// Keeps the `n` best, best first
fn best<T: Copy>(list: &mut Vec<(f32, T)>, n: usize, score: f32, item: T) {
    if list.len() == n && score <= list[n - 1].0 { return; }
    let at = list.partition_point(|o| o.0 >= score);
    list.insert(at, (score, item));
    list.truncate(n);
}

fn highest(x: &[f32], from: usize) -> usize { (from..x.len()).fold(from, |a, i| if x[i] > x[a] { i } else { a }) }

impl Decoder {
    /// `owned`: for each language, letters that only it may write (of those some language claims)
    pub fn load(f: &File, sound_width: usize, owned: &[String]) -> Res<Decoder> {
        let (shape, pieces) = f.tensor("decoder.embedding.weight")?;
        let (&known, sizes) = shape.split_first().ok_or(BROKEN)?;
        let width = sizes.iter().product::<usize>();
        let context = f.size("context")?;
        // How many places the second look takes
        let reach = if f.numbers.contains_key("dec_conv2_k") { f.number("dec_conv2_k")?.max(1) } else { 1 };
        if width == 0 || width % 4 != 0 || context > 16 || reach > context { return Err(MISFIT.into()); }
        let sound_in = f.linear("joiner.encoder_proj", sound_width)?;
        let joint = sound_in.outputs;
        let length = if f.has("joiner.duration_linear.weight") { Some(f.linear("joiner.duration_linear", joint)?) } else { None };
        if length.as_ref().is_some_and(|l| l.outputs < 2) { return Err(MISFIT.into()); }
        let language = if f.has("lang_dec.weight") { f.tensor("lang_dec.weight")?.1.chunks_exact(width).take(owned.len()).map(<[f32]>::to_vec).collect() } else { Vec::new() };
        Ok(Decoder {
            near: near(f, width, context + 1 - reach)?,
            second: if reach > 1 { Some(Second::load(f, width, reach)?) } else { None },
            memory: if f.has("decoder.lstm.weight_ih_l0") { Some(Memory::load(f, width)?) } else { None },
            turn_end: if f.has("eou_head.e.0.weight") { Some(TurnEnd::load(f, sound_width, width)?) } else { None },
            text_in: f.linear_to("joiner.decoder_proj", width, joint)?,
            out: outputs(f, joint, known, owned)?,
            pieces, width, context, language, sound_in, length,
        })
    }

    pub fn finds_turn_end(&self) -> bool { self.turn_end.is_some() }

    fn piece(&self, id: u32) -> &[f32] { &self.pieces[id as usize * self.width..(id as usize + 1) * self.width] }

    /// What a few pieces in a row give. Every 4 channels are mixed with each other.
    fn look(&self, pieces: &[u32]) -> Rc<Vec<f32>> {
        let mut y = vec![0.0; self.width];
        for (near, &id) in self.near.chunks_exact(self.width * 4).zip(pieces).filter(|(_, &id)| id != NONE) {
            for ((y, x), near) in y.as_chunks_mut::<4>().0.iter_mut().zip(self.piece(id).as_chunks::<4>().0).zip(near.as_chunks::<16>().0) {
                for i in 0..4 { for o in 0..4 { y[o] += near[i * 4 + o] * x[i]; } }
            }
        }
        each(&mut y, |v| v.max(0.0));
        Rc::new(y)
    }

    fn looks(&self, recent: &[u32]) -> Looks { recent.windows(self.near.len() / (self.width * 4)).map(|p| self.look(p)).collect() }

    /// The text state from the last pieces alone
    fn recent(&self, looks: &Looks) -> Vec<f32> {
        let d = self.width;
        let mut y = looks[looks.len() - 1].to_vec();
        let Some(s) = &self.second else { return y };
        let mut x = s.bias.clone();
        taps(&mut x, s.near.chunks_exact(d).zip(looks.iter().map(|l| &l[..])));
        let both = s.into.apply(&x);
        let half: Vec<f32> = both[..d / 2].iter().zip(&both[d / 2..]).map(|(v, g)| v * g * sigmoid(*g)).collect();
        for (y, v) in y.iter_mut().zip(s.back.apply(&half)) { *y += s.share * v; }
        y
    }

    /// The memory after one more piece
    fn remember(&self, m: &Memory, id: u32, hidden: &[f32], cell: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let n = hidden.len();
        let mut g = m.from_piece.apply(self.piece(id));
        add(&mut g, &m.from_state.apply(hidden));
        let (mut h, mut c) = (vec![0.0; n], vec![0.0; n]);
        for j in 0..n {
            c[j] = sigmoid(g[n + j]) * cell[j] + sigmoid(g[j]) * tanh(g[2 * n + j]);
            h[j] = sigmoid(g[3 * n + j]) * tanh(c[j]);
        }
        (h, c)
    }

    fn state(&self, pieces: Vec<u32>, looks: Looks, hidden: Vec<f32>, cell: Vec<f32>, language: usize) -> Rc<State> {
        let mut y = self.recent(&looks);
        if let Some(m) = &self.memory { for (y, v) in y.iter_mut().zip(m.out.apply(&hidden)) { *y += m.share * v; } }
        if let Some(l) = self.language.get(language) { add(&mut y, l); }
        Rc::new(State { out: self.text_in.apply(&y), pieces, looks, hidden, cell, ahead: RefCell::default() })
    }

    fn start(&self, language: usize) -> Rc<State> {
        let mut recent = vec![NONE; self.context];
        recent[self.context - 1] = BLANK;
        // The memory has already seen one blank
        let (h, c) = match &self.memory { Some(m) => { let n = m.from_state.inputs; self.remember(m, BLANK, &vec![0.0; n], &vec![0.0; n]) } None => Default::default() };
        let looks = self.looks(&recent);
        self.state(recent, looks, h, c, language)
    }

    fn after(&self, s: &State, id: u32, language: usize, seen: &mut Seen) -> Rc<State> {
        let pieces: Vec<u32> = s.pieces[usize::from(self.memory.is_none())..].iter().copied().chain([id]).collect();
        if let Some(s) = seen.get(&pieces) { return s.clone(); }
        let (h, c) = match &self.memory { Some(m) => self.remember(m, id, &s.hidden, &s.cell), None => Default::default() };
        let last = self.look(&pieces[pieces.len() + s.looks.len() - 1 - self.context..]);
        let state = self.state(pieces.clone(), s.looks[1..].iter().cloned().chain([last]).collect(), h, c, language);
        seen.insert(pieces, state.clone());
        state
    }

    /// Makes sure every state knows its odds on frame `at`
    fn look_ahead(&self, sound: &[f32], at: usize, states: &[Rc<State>], language: usize) {
        let width = self.sound_in.outputs;
        let need: Vec<&Rc<State>> = states.iter().filter(|s| { let a = s.ahead.borrow(); at < a.from || at >= a.from + a.count }).collect();
        if need.is_empty() { return; }
        let count = AHEAD.min(sound.len() / width - at);
        let mut joint = Vec::with_capacity(need.len() * count * width);
        for s in &need { for row in sound[at * width..(at + count) * width].chunks_exact(width) { joint.extend(row.iter().zip(&s.out).map(|(a, b)| tanh(a + b))); } }
        let odds = |l: &Linear| -> Vec<f32> { let mut o = l.apply(&joint); o.chunks_exact_mut(l.outputs).for_each(log_softmax); o };
        let (pieces, lengths) = (odds(&self.out[language].0), self.length.as_ref().map(odds).unwrap_or_default());
        let share = |all: &[f32], n: usize| { let one = all.len() / need.len(); all[n * one..(n + 1) * one].to_vec() };
        for (n, s) in need.iter().enumerate() { s.ahead.replace(Ahead { from: at, count, pieces: share(&pieces, n), lengths: share(&lengths, n) }); }
    }

    /// Follows only the likeliest piece at each step
    fn quick(&self, sound: &[f32], language: usize, seen: &mut Seen) -> Vec<Token> {
        let ids = &self.out[language].1;
        let mut state = self.start(language);
        let (mut tokens, mut at, mut here) = (Vec::new(), 0, 0);
        while at < sound.len() / self.sound_in.outputs {
            self.look_ahead(sound, at, std::slice::from_ref(&state), language);
            let (id, step) = {
                let a = state.ahead.borrow();
                let id = ids[highest(a.pieces(at), 0)];
                // Without text, time must pass
                let least = usize::from(id == BLANK);
                (id, if a.lengths.is_empty() { least } else { highest(a.lengths(at), least) })
            };
            if id == BLANK { at += step; here = 0; continue; }
            tokens.push(Token { id, frame: at as u32 });
            state = self.after(&state, id, language, seen);
            here = if step == 0 { here + 1 } else { 0 };
            at += step;
            if here >= if self.length.is_some() { PER_FRAME } else { PER_FRAME_PLAIN } { at += 1; here = 0; }
        }
        tokens
    }

    /// Follows the `KEEP` likeliest texts
    fn careful(&self, sound: &[f32], language: usize, seen: &mut Seen) -> Vec<Token> {
        let ids = &self.out[language].1;
        let frames = sound.len() / self.sound_in.outputs;
        let mut waiting: Vec<Vec<Text>> = (0..=frames).map(|_| Vec::new()).collect();
        waiting[0].push(Text { state: self.start(language), score: 0.0, tokens: Vec::new(), behind: false });
        for i in 0..frames {
            let mut now = std::mem::take(&mut waiting[i]);
            for round in 0..=PER_FRAME {
                if now.is_empty() { break; }
                now.sort_by(|a, b| b.score.total_cmp(&a.score));
                now.truncate(KEEP);
                // Only the texts that were kept are worth this step
                for t in &mut now { if std::mem::take(&mut t.behind) { t.state = self.after(&t.state, t.tokens[t.tokens.len() - 1].id, language, seen); } }
                self.look_ahead(sound, i, &now.iter().map(|t| t.state.clone()).collect::<Vec<_>>(), language);
                let mut stay = Vec::new();
                for text in &now {
                    let ahead = text.state.ahead.borrow();
                    let lengths = if ahead.lengths.is_empty() { &[f32::NEG_INFINITY, 0.0] } else { ahead.lengths(i) };
                    let mut pieces = Vec::with_capacity(KEEP + 1);
                    for (k, &v) in ahead.pieces(i).iter().enumerate() { best(&mut pieces, KEEP, v, k); }
                    let mut next = Vec::with_capacity(KEEP + 1);
                    for (v, k) in pieces { for (step, l) in lengths.iter().enumerate() {
                        // Nothing written and no time passed would go on forever
                        if (ids[k] != BLANK || step > 0) && l.is_finite() { best(&mut next, KEEP, text.score + v + l, (ids[k], step)); }
                    } }
                    for (score, (id, step)) in next {
                        let mut t = Text { score, ..text.clone() };
                        if id != BLANK { t.tokens.push(Token { id, frame: i as u32 }); t.behind = true; }
                        push(if step == 0 { &mut stay } else { &mut waiting[(i + step).min(frames)] }, t);
                    }
                }
                now = stay;
                if round == PER_FRAME { for t in now.drain(..) { push(&mut waiting[i + 1], t); } }
            }
        }
        waiting[frames].iter().max_by(|a, b| a.score.total_cmp(&b.score)).map(|t| t.tokens.clone()).unwrap_or_default()
    }

    /// The text of the encoder's output
    pub fn text(&self, sound: &[f32], language: usize) -> Vec<Token> {
        let sound = self.sound_in.apply(sound);
        let mut seen = Seen::new();
        let (careful, quick) = (self.careful(&sound, language, &mut seen), self.quick(&sound, language, &mut seen));
        // When words are spread over many spellings, writing nothing can win. Then the quick one is right
        if careful.len() * 2 < quick.len() { quick } else { careful }
    }

    /// Whether the speaker has finished at the end of this output, from 0 to 1
    pub fn turn_end(&self, sound: &[f32], language: usize) -> Option<f32> {
        let t = self.turn_end.as_ref()?;
        let tokens = self.quick(&self.sound_in.apply(sound), language, &mut Seen::new());
        let mut recent = vec![NONE; self.context];
        recent[self.context - 1] = BLANK;
        let text = || tokens.iter().map(|t| t.id).filter(|&id| id != TURN_END);
        recent.extend(text());
        let mut y = self.recent(&self.looks(&recent[recent.len() - self.context..]));
        if let Some(m) = &self.memory {
            let n = m.from_state.inputs;
            let (h, _) = [BLANK].into_iter().chain(text()).fold((vec![0.0; n], vec![0.0; n]), |(h, c), id| self.remember(m, id, &h, &c));
            for (y, v) in y.iter_mut().zip(m.out.apply(&h)) { *y += m.share * v; }
        }
        let frames = (sound.len() / t.frame.inputs).min(TURN_FRAMES);
        let d = t.frame.outputs;
        let mut h = t.frame.apply(&sound[sound.len() - frames * t.frame.inputs..]);
        gelu(&mut h);
        add(&mut h, &t.place[(TURN_FRAMES - frames) * d..]);
        let mut weights = t.weight.apply(&h);
        softmax(&mut weights);
        let mut x = vec![0.0; d];
        for (row, w) in h.chunks_exact(d).zip(&weights) { for (x, v) in x.iter_mut().zip(row) { *x += w * v; } }
        x.extend_from_slice(&h[(frames - 1) * d..]);
        let mut text = t.text.apply(&y);
        gelu(&mut text);
        x.extend(text);
        let mut z = t.hidden.apply(&x);
        gelu(&mut z);
        Some(sigmoid(t.out.apply(&z)[0]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_best() {
        let mut list = Vec::new();
        for (i, s) in [3.0, 1.0, 5.0, 4.0, 2.0].into_iter().enumerate() { best(&mut list, 3, s, i); }
        assert_eq!(list, [(5.0, 2), (4.0, 3), (3.0, 0)]);
        assert_eq!(highest(&[9.0, 1.0, 3.0, 3.0], 1), 2);
        assert!((add_odds(0.25f32.ln(), 0.5f32.ln()) - 0.75f32.ln()).abs() < 1e-6);
    }

    #[test]
    fn a_broken_file_is_an_error() {
        // The pieces' numbers as a single value, without a shape
        let name = b"decoder.embedding.weight";
        let mut file = b"TZF2\0\0\0\0\x01\0\0\0".to_vec();
        file.extend([name.len() as u8, 0]);
        file.extend(name);
        file.extend([0, 0]);
        file.resize(file.len().next_multiple_of(4) + 8, 0);
        let Err(e) = Decoder::load(&File::read(&file).unwrap(), 4, &[String::new()]) else { panic!("깨진 파일을 받아들였다") };
        assert!(e.contains("model file"), "{e}");
    }
}
