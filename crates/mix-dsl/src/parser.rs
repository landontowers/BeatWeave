use crate::ast::*;
use crate::error::DslError;
use crate::lexer::{Span, Token, TokenKind, tokenize};

pub fn parse_script(src: &str) -> Result<MixScript, DslError> {
    let tokens = tokenize(src)?;
    let mut p = Parser { src, tokens, pos: 0, next_id: 1, depth: 0, in_expr: false, operators: 0 };
    p.parse_mix_script()
}

/// A `play` block: its properties, its effect statements, and the span of its braces.
type PlayBlock = (Vec<Assign>, Vec<Spanned<TimelineStmt>>, Span);

/// Beats in a bar: `bar X.Y` counts Y from 1 to this.
const BEATS_PER_BAR: u32 = 4;

struct Parser<'a> {
    /// The source text: `bar X.Y` is read from a number token's text, since as an `f64`
    /// `2.1` and `2.10` are the same number.
    src: &'a str,
    tokens: Vec<Token>,
    pos: usize,
    next_id: NodeId,
    /// How deeply expressions and blocks nest here: capped, so a crafted file fails to parse
    /// instead of overflowing the stack (which aborts the app).
    depth: u32,
    /// Whether an expression is being parsed (so a parenthesized one counts towards it).
    in_expr: bool,
    /// Binary operators in the expression being parsed. `1 + 1 + ...` is parsed in a loop, but
    /// it builds a tree as deep as it is long, and evaluating or dropping that tree recurses.
    operators: u32,
}

/// Nesting deeper than this (parentheses, signs, `at` blocks) is refused.
const MAX_NESTING: u32 = 64;
/// One expression may hold at most this many binary operators: with [`MAX_NESTING`] signs and
/// parentheses its tree stays shallow enough to evaluate and drop on a small thread stack.
const MAX_OPERATORS: u32 = 128;

impl Parser<'_> {
    /// Runs `f` one level deeper, refusing to go past [`MAX_NESTING`].
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T, DslError>) -> Result<T, DslError> {
        if self.depth >= MAX_NESTING {
            let span = self.peek().span;
            return Err(DslError::Parse {
                start: span.start,
                end: span.end,
                msg: format!("nested more than {MAX_NESTING} levels deep"),
            });
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }

    fn alloc_id(&mut self) -> NodeId {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn peek_nth(&self, n: usize) -> &Token {
        self.tokens.get(self.pos + n).unwrap_or_else(|| self.tokens.last().unwrap())
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if !matches!(tok.kind, TokenKind::Eof) {
            self.pos += 1;
        }
        tok
    }

    fn expect_ident(&mut self) -> Result<(String, Span), DslError> {
        let tok = self.bump();
        match tok.kind {
            TokenKind::Ident(s) => Ok((s, tok.span)),
            _ => Err(DslError::Parse {
                start: tok.span.start,
                end: tok.span.end,
                msg: format!("expected identifier, got {:?}", tok.kind),
            }),
        }
    }

    fn expect_keyword(&mut self, kw: &str) -> Result<Span, DslError> {
        let tok = self.bump();
        match &tok.kind {
            TokenKind::Ident(s) if s == kw => Ok(tok.span),
            _ => Err(DslError::Parse {
                start: tok.span.start,
                end: tok.span.end,
                msg: format!("expected keyword '{kw}', got {:?}", tok.kind),
            }),
        }
    }

    fn expect_string(&mut self) -> Result<(String, Span), DslError> {
        let tok = self.bump();
        match tok.kind {
            TokenKind::StringLit(s) => Ok((s, tok.span)),
            _ => Err(DslError::Parse {
                start: tok.span.start,
                end: tok.span.end,
                msg: format!("expected string literal, got {:?}", tok.kind),
            }),
        }
    }

    fn expect_kind(&mut self, expected: &TokenKind) -> Result<Span, DslError> {
        let tok = self.bump();
        if std::mem::discriminant(&tok.kind) == std::mem::discriminant(expected) {
            Ok(tok.span)
        } else {
            Err(DslError::Parse {
                start: tok.span.start,
                end: tok.span.end,
                msg: format!("expected {:?}, got {:?}", expected, tok.kind),
            })
        }
    }

    fn peek_is_keyword(&self, kw: &str) -> bool {
        matches!(&self.peek().kind, TokenKind::Ident(s) if s == kw)
    }

    fn parse_mix_script(&mut self) -> Result<MixScript, DslError> {
        let mut items = Vec::new();
        while !matches!(self.peek().kind, TokenKind::Eof) {
            items.push(self.parse_top_item()?);
        }
        Ok(MixScript { items })
    }

    fn parse_top_item(&mut self) -> Result<Spanned<TopItem>, DslError> {
        let (kw, start_span) = self.expect_ident()?;
        let item = match kw.as_str() {
            "set" => {
                let (props, end) = self.parse_assign_block()?;
                Spanned { id: self.alloc_id(), span: Span { start: start_span.start, end }, node: TopItem::Set(props) }
            }
            "track" => {
                let (id, _) = self.expect_ident()?;
                let (path, path_span) = self.expect_string()?;
                // Without a block the declaration ends at its path, not at the next token: edits
                // that append to the declaration must not land in whatever follows it.
                let (props, block) = if matches!(self.peek().kind, TokenKind::LBrace) {
                    let open = self.peek().span.start;
                    let (props, end) = self.parse_assign_block()?;
                    (props, Some(Span { start: open, end }))
                } else {
                    (Vec::new(), None)
                };
                let end = block.map_or(path_span.end, |b| b.end);
                Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TopItem::Track(TrackDecl { id, path, props, block }),
                }
            }
            "preset" => {
                let (name, _) = self.expect_ident()?;
                self.expect_kind(&TokenKind::Colon)?;
                let (kind, _) = self.expect_ident()?;
                let (props, end) = self.parse_assign_block()?;
                Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TopItem::Preset(PresetDecl { name, kind, props }),
                }
            }
            "template" => {
                let (name, _) = self.expect_ident()?;
                self.expect_kind(&TokenKind::LParen)?;
                let mut params = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                    let (p_name, _) = self.expect_ident()?;
                    let default = if matches!(self.peek().kind, TokenKind::Eq) {
                        self.bump();
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    params.push(TemplateParam { name: p_name, default });
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                self.expect_kind(&TokenKind::RParen)?;
                self.expect_kind(&TokenKind::LBrace)?;
                let mut body = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                    body.push(self.parse_timeline_stmt()?);
                }
                let end = self.expect_kind(&TokenKind::RBrace)?.end;
                Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TopItem::Template(TemplateDecl { name, params, body }),
                }
            }
            "timeline" => {
                self.expect_kind(&TokenKind::LBrace)?;
                let mut stmts = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                    stmts.push(self.parse_timeline_stmt()?);
                }
                let end = self.expect_kind(&TokenKind::RBrace)?.end;
                Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TopItem::Timeline(stmts),
                }
            }
            other => {
                return Err(DslError::Parse {
                    start: start_span.start,
                    end: start_span.end,
                    msg: format!("unexpected top-level item '{other}'"),
                });
            }
        };
        Ok(item)
    }

    /// `{ cue_in = 32b  duration = 128b  set send.echo = 50% at 150b ... }`: properties and the
    /// song's own effect statements, in any order.
    fn parse_play_block(&mut self) -> Result<PlayBlock, DslError> {
        let open = self.expect_kind(&TokenKind::LBrace)?;
        let mut props = Vec::new();
        let mut effects = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let is_prop =
                matches!(self.peek().kind, TokenKind::Ident(_)) && matches!(self.peek_nth(1).kind, TokenKind::Eq);
            if is_prop {
                let (key, k_span) = self.expect_ident()?;
                self.expect_kind(&TokenKind::Eq)?;
                let value = self.parse_expr()?;
                let span = Span { start: k_span.start, end: value.span.end };
                props.push(Assign { key, value, span });
            } else {
                effects.push(self.parse_timeline_stmt()?);
            }
        }
        let close = self.expect_kind(&TokenKind::RBrace)?;
        Ok((props, effects, Span { start: open.start, end: close.end }))
    }

    fn parse_assign_block(&mut self) -> Result<(Vec<Assign>, usize), DslError> {
        self.expect_kind(&TokenKind::LBrace)?;
        let mut assigns = Vec::new();
        while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
            let (key, k_span) = self.expect_ident()?;
            self.expect_kind(&TokenKind::Eq)?;
            let value = self.parse_expr()?;
            let span = Span { start: k_span.start, end: value.span.end };
            assigns.push(Assign { key, value, span });
        }
        let end = self.expect_kind(&TokenKind::RBrace)?.end;
        Ok((assigns, end))
    }

    fn parse_timeline_stmt(&mut self) -> Result<Spanned<TimelineStmt>, DslError> {
        self.nested(Self::parse_timeline_stmt_here)
    }

    fn parse_timeline_stmt_here(&mut self) -> Result<Spanned<TimelineStmt>, DslError> {
        let (kw, start_span) = self.expect_ident()?;
        match kw.as_str() {
            "play" => {
                let (track_id, _) = self.expect_ident()?;
                self.expect_keyword("on")?;
                self.expect_keyword("deck")?;
                let (deck, deck_span) = self.expect_ident()?;
                self.expect_keyword("at")?;
                let at = self.parse_time_expr()?;
                let (props, effects, block) = if matches!(self.peek().kind, TokenKind::LBrace) {
                    let (props, effects, block) = self.parse_play_block()?;
                    (props, effects, Some(block))
                } else {
                    (Vec::new(), Vec::new(), None)
                };
                let end = block.map_or(at.span.end, |b| b.end);
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::Play(PlayStmt { track_id, deck, deck_span, at, props, effects, block }),
                })
            }
            "at" => {
                let at = self.parse_time_expr()?;
                self.expect_kind(&TokenKind::LBrace)?;
                let mut body = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RBrace | TokenKind::Eof) {
                    body.push(self.parse_timeline_stmt()?);
                }
                let end = self.expect_kind(&TokenKind::RBrace)?.end;
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::At(AtBlock { at, body }),
                })
            }
            "ramp" => {
                let target = self.parse_target()?;
                self.expect_keyword("from")?;
                let from_val = self.parse_expr()?;
                self.expect_keyword("at")?;
                let from_at = self.parse_time_expr()?;
                let mut legs = Vec::new();
                let mut end;
                loop {
                    self.expect_keyword("to")?;
                    let to_val = self.parse_expr()?;
                    self.expect_keyword("at")?;
                    let to_at = self.parse_time_expr()?;
                    end = to_at.span.end;
                    let curve = if self.peek_is_keyword("curve") {
                        self.bump();
                        let (c_name, c_span) = self.expect_ident()?;
                        let mut c_end = c_span.end;
                        let node = if matches!(self.peek().kind, TokenKind::LParen) {
                            self.bump();
                            let tok = self.bump();
                            let tension = match tok.kind {
                                TokenKind::Number(n) => n,
                                _ => {
                                    return Err(DslError::Parse {
                                        start: tok.span.start,
                                        end: tok.span.end,
                                        msg: format!("expected numeric curve tension after '(', got {:?}", tok.kind),
                                    });
                                }
                            };
                            let rp_span = self.expect_kind(&TokenKind::RParen)?;
                            c_end = rp_span.end;
                            format!("{c_name}({tension})")
                        } else {
                            c_name
                        };
                        end = c_end;
                        Some(Spanned { id: self.alloc_id(), span: Span { start: c_span.start, end: c_end }, node })
                    } else {
                        None
                    };
                    legs.push(RampLeg { to_val, to_at, curve });
                    if !self.peek_is_keyword("to") {
                        break;
                    }
                }
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::Ramp(RampStmt { target, from_val, from_at, legs }),
                })
            }
            "set" | "point" => {
                let isolated = kw == "point";
                let target = self.parse_target()?;
                self.expect_kind(&TokenKind::Eq)?;
                let value = self.parse_expr()?;
                let mut end = value.span.end;
                let at = if self.peek_is_keyword("at") {
                    self.bump();
                    let t = self.parse_time_expr()?;
                    end = t.span.end;
                    Some(t)
                } else {
                    None
                };
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::SetParam(SetParamStmt { target, value, at, isolated }),
                })
            }
            "use" => {
                self.expect_keyword("preset")?;
                let (preset_name, name_span) = self.expect_ident()?;
                let mut end = name_span.end;
                let deck = if self.peek_is_keyword("on") {
                    self.bump();
                    self.expect_keyword("deck")?;
                    let (deck, deck_span) = self.expect_ident()?;
                    end = deck_span.end;
                    Some(deck)
                } else {
                    None
                };
                let at = if self.peek_is_keyword("at") {
                    self.bump();
                    let t = self.parse_time_expr()?;
                    end = t.span.end;
                    Some(t)
                } else {
                    None
                };
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::UsePreset(UsePresetStmt { preset_name, deck, at }),
                })
            }
            "apply" => {
                let (template_name, _) = self.expect_ident()?;
                self.expect_kind(&TokenKind::LParen)?;
                let mut args = Vec::new();
                while !matches!(self.peek().kind, TokenKind::RParen | TokenKind::Eof) {
                    let (a_name, a_span) = self.expect_ident()?;
                    self.expect_kind(&TokenKind::Eq)?;
                    let value = self.parse_expr()?;
                    let span = Span { start: a_span.start, end: value.span.end };
                    args.push(TemplateArg { name: a_name, value, span });
                    if matches!(self.peek().kind, TokenKind::Comma) {
                        self.bump();
                    } else {
                        break;
                    }
                }
                let end = self.expect_kind(&TokenKind::RParen)?.end;
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: start_span.start, end },
                    node: TimelineStmt::ApplyTemplate(ApplyTemplateStmt { template_name, args }),
                })
            }
            other => Err(DslError::Parse {
                start: start_span.start,
                end: start_span.end,
                msg: format!("unexpected timeline statement '{other}'"),
            }),
        }
    }

    fn parse_target(&mut self) -> Result<TargetExpr, DslError> {
        let (head, _) = self.expect_ident()?;
        match head.as_str() {
            "tempo" => Ok(TargetExpr::Tempo),
            "crossfader" => Ok(TargetExpr::Crossfader),
            "deck" | "bus" => {
                self.expect_kind(&TokenKind::LBracket)?;
                let (id, _) = self.expect_ident()?;
                self.expect_kind(&TokenKind::RBracket)?;
                let mut path = Vec::new();
                while matches!(self.peek().kind, TokenKind::Dot) {
                    self.bump();
                    let (seg, _) = self.expect_ident()?;
                    path.push(seg);
                }
                if head == "deck" {
                    Ok(TargetExpr::DeckField { deck: ExprOrIdent::Ident(id), path })
                } else {
                    Ok(TargetExpr::BusField { bus: ExprOrIdent::Ident(id), path })
                }
            }
            _ => {
                let mut path = vec![head];
                while matches!(self.peek().kind, TokenKind::Dot) {
                    self.bump();
                    let (seg, _) = self.expect_ident()?;
                    path.push(seg);
                }
                Ok(TargetExpr::SongField { path })
            }
        }
    }

    /// The `X.Y` after `bar`, read from the token's text: a whole bar from 1, then an optional
    /// beat from 1 to [`BEATS_PER_BAR`]. Returns the bar, the beat and where the token ends.
    fn parse_bar_beat(&mut self) -> Result<(f64, f64, usize), DslError> {
        let tok = self.bump();
        let err = |msg: String| DslError::Parse { start: tok.span.start, end: tok.span.end, msg };
        if !matches!(tok.kind, TokenKind::Number(_)) {
            return Err(err("expected bar number after 'bar'".into()));
        }
        let raw = &self.src[tok.span.start..tok.span.end];
        let (bar_txt, beat_txt) = match raw.split_once('.') {
            Some((bar, beat)) => (bar, Some(beat)),
            None => (raw, None),
        };
        let bar = bar_txt
            .parse::<u32>()
            .ok()
            .filter(|b| *b >= 1)
            .ok_or_else(|| err(format!("bar '{raw}': the bar is a whole number from 1")))?;
        let beat = match beat_txt {
            None => 1,
            Some(b) => b.parse::<u32>().ok().filter(|b| (1..=BEATS_PER_BAR).contains(b)).ok_or_else(|| {
                err(format!("bar '{raw}': the beat after the dot is a whole number from 1 to {BEATS_PER_BAR}"))
            })?,
        };
        Ok((bar as f64, beat as f64, tok.span.end))
    }

    fn parse_time_expr(&mut self) -> Result<Spanned<TimeExpr>, DslError> {
        let start = self.peek().span.start;
        if self.peek_is_keyword("bar") {
            self.bump();
            let (bar, beat, end) = self.parse_bar_beat()?;
            return Ok(Spanned { id: self.alloc_id(), span: Span { start, end }, node: TimeExpr::BarBeat(bar, beat) });
        }

        if let TokenKind::TimecodeSec(sec) = self.peek().kind {
            let tok = self.bump();
            return Ok(Spanned { id: self.alloc_id(), span: tok.span, node: TimeExpr::Seconds(sec) });
        }

        if matches!(self.peek().kind, TokenKind::Plus | TokenKind::Minus) {
            let expr = self.parse_expr()?;
            let span = expr.span;
            return Ok(Spanned { id: self.alloc_id(), span, node: TimeExpr::RelativeBeats(expr) });
        }

        let expr = self.parse_expr()?;
        let span = expr.span;
        if let Expr::Number(v, Unit::Seconds) = expr.node {
            return Ok(Spanned { id: self.alloc_id(), span, node: TimeExpr::Seconds(v) });
        }
        Ok(Spanned { id: self.alloc_id(), span, node: TimeExpr::AbsoluteBeats(expr) })
    }

    fn parse_expr(&mut self) -> Result<Spanned<Expr>, DslError> {
        if self.in_expr {
            return self.parse_sum();
        }
        self.in_expr = true;
        self.operators = 0;
        let result = self.parse_sum();
        self.in_expr = false;
        result
    }

    /// Counts one binary operator against [`MAX_OPERATORS`].
    fn count_operator(&mut self) -> Result<(), DslError> {
        self.operators += 1;
        if self.operators > MAX_OPERATORS {
            let span = self.peek().span;
            return Err(DslError::Parse {
                start: span.start,
                end: span.end,
                msg: format!("an expression may have at most {MAX_OPERATORS} operators"),
            });
        }
        Ok(())
    }

    fn parse_sum(&mut self) -> Result<Spanned<Expr>, DslError> {
        let mut lhs = self.parse_term()?;
        while matches!(self.peek().kind, TokenKind::Plus | TokenKind::Minus) {
            self.count_operator()?;
            let op = match self.bump().kind {
                TokenKind::Plus => BinOp::Add,
                TokenKind::Minus => BinOp::Sub,
                _ => unreachable!(),
            };
            let rhs = self.parse_term()?;
            let span = Span { start: lhs.span.start, end: rhs.span.end };
            lhs = Spanned { id: self.alloc_id(), span, node: Expr::Binary(Box::new(lhs), op, Box::new(rhs)) };
        }
        Ok(lhs)
    }

    fn parse_term(&mut self) -> Result<Spanned<Expr>, DslError> {
        let mut lhs = self.parse_unary()?;
        while matches!(self.peek().kind, TokenKind::Star | TokenKind::Slash) {
            self.count_operator()?;
            let op = match self.bump().kind {
                TokenKind::Star => BinOp::Mul,
                TokenKind::Slash => BinOp::Div,
                _ => unreachable!(),
            };
            let rhs = self.parse_unary()?;
            let span = Span { start: lhs.span.start, end: rhs.span.end };
            lhs = Spanned { id: self.alloc_id(), span, node: Expr::Binary(Box::new(lhs), op, Box::new(rhs)) };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Spanned<Expr>, DslError> {
        self.nested(Self::parse_unary_here)
    }

    fn parse_unary_here(&mut self) -> Result<Spanned<Expr>, DslError> {
        if matches!(self.peek().kind, TokenKind::Plus) {
            self.bump();
            return self.parse_unary();
        }
        if matches!(self.peek().kind, TokenKind::Minus) {
            let m_span = self.bump().span;
            let inner = self.parse_unary()?;
            let span = Span { start: m_span.start, end: inner.span.end };
            return Ok(Spanned { id: self.alloc_id(), span, node: Expr::Neg(Box::new(inner)) });
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Spanned<Expr>, DslError> {
        let tok = self.bump();
        match tok.kind {
            TokenKind::Number(n) => {
                let mut end = tok.span.end;
                let unit = if matches!(self.peek().kind, TokenKind::Percent) {
                    end = self.bump().span.end;
                    Unit::Percent
                } else if let TokenKind::Ident(ref u) = self.peek().kind {
                    match u.as_str() {
                        "dB" => {
                            end = self.bump().span.end;
                            Unit::Db
                        }
                        "Hz" => {
                            end = self.bump().span.end;
                            Unit::Hz
                        }
                        "kHz" => {
                            end = self.bump().span.end;
                            Unit::Khz
                        }
                        "b" => {
                            end = self.bump().span.end;
                            Unit::Beats
                        }
                        "s" => {
                            end = self.bump().span.end;
                            Unit::Seconds
                        }
                        _ => Unit::None,
                    }
                } else {
                    Unit::None
                };
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: tok.span.start, end },
                    node: Expr::Number(n, unit),
                })
            }
            TokenKind::TimecodeSec(sec) => {
                Ok(Spanned { id: self.alloc_id(), span: tok.span, node: Expr::Number(sec, Unit::Seconds) })
            }
            TokenKind::Ident(s) if s == "bar" => {
                let (bar, beat, end) = self.parse_bar_beat()?;
                let total_beats = (bar - 1.0) * BEATS_PER_BAR as f64 + (beat - 1.0);
                Ok(Spanned {
                    id: self.alloc_id(),
                    span: Span { start: tok.span.start, end },
                    node: Expr::Number(total_beats, Unit::Beats),
                })
            }
            TokenKind::Ident(s) => Ok(Spanned { id: self.alloc_id(), span: tok.span, node: Expr::Ident(s) }),
            TokenKind::StringLit(s) => Ok(Spanned { id: self.alloc_id(), span: tok.span, node: Expr::StringLit(s) }),
            TokenKind::LParen => {
                let inner = self.parse_expr()?;
                self.expect_kind(&TokenKind::RParen)?;
                Ok(inner)
            }
            other => Err(DslError::Parse {
                start: tok.span.start,
                end: tok.span.end,
                msg: format!("unexpected token in expression: {other:?}"),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_mix_script_with_templates_and_ramps() {
        let src = r#"
            set { sample_rate = 48000 initial_bpm = 124.0 }
            track t1 "a.flac" { bpm = 124.0 downbeat = 0:00.400s }
            preset warm : filter { mode = hpf resonance = 0.35 }
            template swap(from_deck, to_deck, bars = 16) {
                ramp deck[to_deck].fader from 0% at +0b to 100% at +bars*0.5b curve s_curve
            }
            timeline {
                play t1 on deck A at bar 1.1 { cue_in = bar 1.1 duration = 64b }
                at bar 49.1 {
                    apply swap(from_deck = A, to_deck = B, bars = 16)
                    ramp tempo from 124.0 at +0b to 126.0 at +16b curve linear
                }
            }
        "#;
        let ast = parse_script(src).expect("parse script");
        assert_eq!(ast.items.len(), 5);
    }

    #[test]
    fn bar_positions_are_whole_bars_and_beats_one_to_four() {
        // CORE-16: `bar 2.12` was read as bar 2 beat 1, `bar 3.5` as a beat in the next bar.
        for (pos, bad) in [("bar 2.12", "2.12"), ("bar 3.5", "3.5"), ("bar 0.1", "0.1"), ("bar 2.0", "2.0")] {
            for src in [
                format!("timeline {{ set deck[A].fader = 0% at {pos} }}"),
                format!("timeline {{ at ({pos} + 1b) {{ }} }}"),
            ] {
                let Err(DslError::Parse { start, end, .. }) = parse_script(&src) else {
                    panic!("accepted {src}");
                };
                assert_eq!(&src[start..end], bad, "{src}");
            }
        }
        let src = "timeline { set deck[A].fader = 0% at bar 17.3 }";
        let mix = crate::compile_script(&parse_script(src).unwrap(), &Default::default()).unwrap();
        assert!((mix.automations[0].keyframes[0].time.beat - 66.0).abs() < 1e-9);
        let src = "timeline { at (bar 17.3) { set deck[A].fader = 0% at +0b } }";
        let mix = crate::compile_script(&parse_script(src).unwrap(), &Default::default()).unwrap();
        assert!((mix.automations[0].keyframes[0].time.beat - 66.0).abs() < 1e-9);
    }

    #[test]
    fn reports_parse_errors_with_span() {
        assert!(parse_script("unknown_block { }").is_err());
        assert!(parse_script("timeline { ramp deck[A].fader 0% at 0b to 100% at 4b }").is_err());
        // A bare target parses (it is a song effect's target); outside a song it fails to compile.
        let bare = parse_script("timeline { ramp bad_target from 0% at 0b to 100% at 4b }").unwrap();
        assert!(crate::compile_script(&bare, &Default::default()).is_err());
    }

    #[test]
    fn parses_expressions_curves_and_markers() {
        let src = r#"
            track a "a.flac" { bpm = 120.0 }
            timeline {
                play a on deck A at bar 1.1 { duration = 32b }
                at (1 + 3 * 4b) {
                    ramp crossfader from -100% at +0b to 100% at +8b curve exp
                    ramp deck[A].eq.low from 100% at +0b to 0% at +4b curve log
                    ramp deck[A].eq.mid from 100% at +0b to 0% at +4b curve step
                }
            }
        "#;
        let ast = parse_script(src).unwrap();
        let mix = crate::compile_script(&ast, &Default::default()).unwrap();
        assert_eq!(mix.markers.len(), 1);
        assert_eq!(mix.markers[0].title, "a");
        let xf = mix.automations.iter().find(|a| a.target == mix_types::ParamTarget::Crossfader).unwrap();
        assert!((xf.keyframes[0].time.beat - 13.0).abs() < 1e-9);
    }
}
