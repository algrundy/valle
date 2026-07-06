use crate::{
    ast::{refuse::FieldRef, value::ValueExpr},
    parse::{
        aux::format_errors,
        syn::{ident_parser, string_lit_parser},
    },
};
use anyhow::{anyhow, Result};
use chumsky::prelude::*;

// pub fn field_ref_parser<'src>(
// ) -> impl Parser<'src, &'src str, FieldRef, extra::Err<Rich<'src, char>>> + Clone {
//     let dollar = just('$')
//         .ignore_then(ident_parser())
//         .then(ident_parser().delimited_by(just('{'), just('}')))
//         .map(|(source, field)| FieldRef::new(source, field, format!("${}{{{}}}", source, field)));

//     let at = just('@')
//         .ignore_then(ident_parser())
//         .then(ident_parser().delimited_by(just('('), just(')')))
//         .map(|(source, field)| FieldRef::new(source, field, format!("@{}({})", source, field)));

//     dollar.or(at).then_ignore(end())
// }

pub fn field_ref_parser<'src>(
) -> impl Parser<'src, &'src str, FieldRef, extra::Err<Rich<'src, char>>> + Clone {
    fn ref_variant<'src>(
        sigil: char,
        open: char,
        close: char,
    ) -> impl Parser<'src, &'src str, FieldRef, extra::Err<Rich<'src, char>>> + Clone {
        just(sigil)
            .ignore_then(ident_parser())
            .then(ident_parser().delimited_by(just(open), just(close)))
            .map(move |(source, field)| {
                let raw = format!("{sigil}{source}{open}{field}{close}");
                FieldRef::new(source, field, raw)
            })
    }

    let dollar = ref_variant('$', '{', '}');
    let at = ref_variant('@', '(', ')');

    dollar.or(at).then_ignore(end())
}

fn field_value_variant<'src>(
    sigil: char,
    open: char,
    close: char,
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    just(sigil)
        .ignore_then(ident_parser())
        .then(ident_parser().delimited_by(just(open), just(close)))
        .map(move |(source, field)| {
            let raw = format!("{sigil}{source}{open}{field}{close}");
            ValueExpr::field(source, field, raw)
        })
}

pub fn field_value_parser<'src>(
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    field_value_variant('$', '{', '}')
        .or(field_value_variant('@', '(', ')'))
        .then_ignore(end())
}

fn typed_field_variant<'src>(
    sigil: char,
    open: char,
    close: char,
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    just(sigil)
        .ignore_then(ident_parser())
        .then(
            ident_parser()
                .then_ignore(just(',').padded())
                .then(string_lit_parser())
                .delimited_by(just(open), just(close)),
        )
        .map(move |(source, (field, type_name))| {
            let raw = format!("{sigil}{source}{open}{field}, \"{type_name}\"{close}");
            ValueExpr::typed_field(source, field, type_name.clone(), raw)
        })
}

pub fn typed_field_parser<'src>(
) -> impl Parser<'src, &'src str, ValueExpr, extra::Err<Rich<'src, char>>> + Clone {
    typed_field_variant('$', '{', '}')
        .or(typed_field_variant('@', '(', ')'))
        .then_ignore(end())
}

pub fn parse_field_ref(input: &str) -> Result<FieldRef> {
    let raw = input.trim();
    let parsed = field_ref_parser().parse(raw).into_result();

    parsed.map_err(|errs| anyhow!("bad field ref `{raw}`: {}", format_errors(errs)))
}
