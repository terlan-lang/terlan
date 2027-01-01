/**
 * Tree-sitter grammar scaffold for Terlan.
 *
 * Inputs:
 * - Terlan source files using `.terl`, `.terls`, or `.terli`.
 *
 * Outputs:
 * - A syntax tree that recognizes module/import headers, declarations,
 *   annotations, expressions, comments, strings, and interpolation islands.
 *
 * Transformation:
 * - Provides editor-oriented structure only. The compiler grammar remains the
 *   source of truth for parsing, validation, and diagnostics.
 */
module.exports = grammar({
  name: "terlan",

  extras: ($) => [/\s/, $.line_comment, $.block_comment],

  word: ($) => $._identifier_word,
  externals: ($) => [$._sql_raw_block, $._interpolated_string],

  conflicts: ($) => [
    [$.record_expression, $.record_pattern],
    [$.map_pattern_field, $._field_identifier],
    [$.implication_type_parameter, $._type_name_ref],
    [$._top_level_item, $.function_declaration],
    [$._top_level_item, $.expression],
    [$.annotation],
    [$.import_declaration],
    [$.config_declaration, $._raw_block],
    [$.receiver, $.parameter],
    [$.function_declaration, $._name_ref],
    [$.expression, $.raw_block_expression],
    [$.identifier, $.raw_block_expression],
    [$.expression, $._name_ref],
    [$._body],
    [$.expression, $.pattern],
    [$.forwarded_variant, $.pattern],
    [$.record_expression, $.expression, $.record_pattern],
    [$._list_element_expression, $.pattern],
    [$.bare_refutable_pattern, $.pattern],
    [$.constructor_pattern, $._name_ref],
    [$.expression, $.constructor_pattern, $._name_ref],
    [$.list_expression, $.list_pattern],
    [$.shape_pattern, $.tuple_pattern],
    [$.shape_pattern, $.list_pattern],
    [$.shape_list_pattern, $.list_pattern],
    [$.binary_layout_expression, $.binary_layout_pattern],
    [$.type_expression, $._type_name_ref]
  ],

  rules: {
    source_file: ($) =>
      seq(
        repeat($._top_level_item),
        optional(choice(seq($.module_declaration, repeat($._top_level_item)), $.script_body))
      ),

    script_body: ($) => seq($._body, "."),

    _top_level_item: ($) =>
      choice(
        $.import_declaration,
        $.annotation,
        $.constant_declaration,
        $.const_function_declaration,
        $.type_declaration,
        $.shape_declaration,
        $.struct_declaration,
        $.trait_declaration,
        $.impl_declaration,
        $.template_declaration,
        $.template_element,
        $.interpolation,
        $.function_declaration,
        $.constructor_declaration,
        $.config_declaration
      ),

    module_declaration: ($) =>
      seq("module", field("name", $.qualified_identifier), "."),

    import_declaration: ($) =>
      seq(
        "import",
        field("path", $.qualified_identifier),
        optional(seq(".", $.import_selection)),
        "."
      ),

    import_selection: ($) =>
      seq("{", commaSep1(choice($.identifier, $.type_identifier)), "}"),

    annotation: ($) => seq("@", field("name", $._name_ref), optional($.annotation_body)),

    annotation_body: ($) => seq("{", repeat($._annotation_item), "}"),

    _annotation_item: ($) =>
      choice($.annotation_assignment, $.annotation_section, $.expression),

    annotation_assignment: ($) =>
      seq(field("name", $.identifier), choice("=", ":"), field("value", $.expression)),

    annotation_section: ($) =>
      seq(field("name", $.identifier), "=", "{", repeat($._annotation_item), "}"),

    type_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        optional("opaque"),
        "type",
        field("name", $.type_identifier),
        optional($.type_parameters),
        optional(choice(
          seq("=", field("body", $.type_expression)),
          seq(
            ":",
            field("representation", $.type_expression),
            "=",
            sep1($.valued_union_arm, "|")
          )
        )),
        "."
      ),

    valued_union_arm: ($) =>
      seq(
        field("name", $.type_identifier),
        "=",
        field("value", alias($._list_element_expression, $.expression))
      ),

    constant_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "const",
        field("name", choice($.type_identifier, $.identifier)),
        optional(seq(":", field("type", $.type_expression))),
        "=",
        field("value", $.expression),
        "."
      ),

    const_function_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "const",
        field("name", $.identifier),
        $.parameters,
        ":",
        field("type", $.type_expression),
        "->",
        field("body", $.expression),
        "."
      ),

    shape_declaration: ($) =>
      prec(
        2,
        seq(
          optional($.pub_keyword),
          "shape",
          field("name", $.type_identifier),
          optional($.shape_parameters),
          "=",
          field("body", $.shape_pattern),
          optional($.shape_guard_clause),
          "."
        )
      ),

    shape_parameters: ($) => seq("(", optional(commaSep1($.identifier)), ")"),

    shape_guard_clause: ($) => seq("where", $.shape_guard_expression),

    shape_guard_expression: ($) =>
      choice(
        $.shape_guard_binary_expression,
        $.identifier,
        $.type_identifier,
        $.number,
        $.string,
        seq("(", $.shape_guard_expression, ")")
      ),

    shape_guard_binary_expression: ($) =>
      prec.left(
        1,
        seq(
          $.shape_guard_expression,
          choice(
            "+",
            "-",
            "*",
            "/",
            "==",
            "!=",
            ">=",
            "<=",
            ">",
            "<",
            "in",
            "..",
            "and",
            "or"
          ),
          $.shape_guard_expression
        )
      ),

    shape_pattern: ($) =>
      choice(
        $.shape_tuple_pattern,
        $.shape_list_pattern,
        $.shape_constructor_pattern,
        $.pattern
      ),

    shape_tuple_pattern: ($) => seq("{", optional(commaSep1($.shape_pattern)), "}"),

    shape_list_pattern: ($) => seq("[", optional(commaSep1($.shape_pattern)), "]"),

    shape_constructor_pattern: ($) =>
      seq($._name_ref, "(", optional(commaSep1($.shape_pattern)), ")"),

    struct_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "struct",
        field("name", $.type_identifier),
        optional(alias($.callable_type_parameters, $.type_parameters)),
        optional($.struct_includes),
        optional($.implements_clause),
        optional(seq("{", optional(commaSep1($.field_declaration)), "}")),
        "."
      ),

    struct_includes: ($) =>
      seq("includes", commaSepNoTrailing(choice($._type_name_ref, $.generic_type))),

    implements_clause: ($) =>
      prec.right(seq("implements", commaSepNoTrailing($.type_expression))),

    trait_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "trait",
        field("name", $.type_identifier),
        optional($.type_parameters),
        "{",
        repeat(choice($.associated_constant_declaration, $.function_signature, $.function_declaration)),
        "}",
        "."
      ),

    impl_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "impl",
        field("trait", $.impl_trait_ref),
        "for",
        field("target", $.type_expression),
        "{",
        repeat(choice($.impl_constant_declaration, $.function_declaration)),
        "}",
        "."
      ),

    associated_constant_declaration: ($) =>
      seq("const", field("name", $.type_identifier), ":", $.type_expression, optional(seq("=", $.expression)), "."),

    impl_constant_declaration: ($) =>
      seq("const", field("name", $.type_identifier), optional(seq(":", $.type_expression)), "=", $.expression, "."),

    impl_trait_ref: ($) =>
      seq(
        $._type_name_ref,
        optional(
          seq(
            "[",
            commaSep1(choice($.type_expression, $.implication_type_parameter)),
            "]"
          )
        )
      ),

    template_declaration: ($) =>
      seq(
        "template",
        field("name", $.type_identifier),
        "from",
        field("source", $.string),
        "{",
        repeat($.template_parameter),
        "}",
        "."
      ),

    template_parameter: ($) =>
      seq(field("name", $.identifier), ":", $.type_expression, optional(",")),

    constructor_declaration: ($) =>
      seq(
        optional($.pub_keyword),
        "constructor",
        field("name", $.type_identifier),
        optional($.type_parameters),
        choice(
          seq("{", $.constructor_clause, repeat(seq(";", $.constructor_clause)), "}"),
          seq(
            $.parameters,
            choice(
              seq("->", $._body),
              seq(".", $.constructor_arm, repeat(seq(";", $.constructor_arm)))
            )
          )
        ),
        "."
      ),

    constructor_arm: ($) =>
      seq(
        field("name", $.type_identifier),
        "(", commaSep1($.pattern), ")",
        optional($.guard_clause), "->", $.expression
      ),

    constructor_clause: ($) =>
      seq($.parameters, ":", $.type_expression, "->", $._body),

    _body: ($) => seq($.expression, repeat(seq(";", $.expression))),

    function_declaration: ($) =>
      prec.dynamic(
        1,
        seq(
          repeat($.annotation),
          optional($.pub_keyword),
          optional($.receiver),
          field("name", $.identifier),
          optional(alias($.callable_type_parameters, $.type_parameters)),
          $.parameters,
          optional(seq(":", $.type_expression)),
          optional($.guard_clause),
          "->",
          $._body,
          "."
        )
      ),

    function_signature: ($) =>
      seq(
        optional($.receiver),
        field("name", $.identifier),
        optional(alias($.callable_type_parameters, $.type_parameters)),
        $.parameters,
        optional(seq(":", $.type_expression)),
        "."
      ),

    receiver: ($) =>
      seq("(", optional("mut"), field("name", $.identifier), ":", $.type_expression, ")"),

    parameters: ($) => seq("(", optional(commaSep1($.parameter)), ")"),

    parameter: ($) =>
      choice(
        seq(field("name", $.identifier), ":", $.type_expression, optional(seq("=", $.expression))),
        seq(field("pattern", $.parameter_pattern), ":", $.type_expression),
        $.pattern
      ),

    field_declaration: ($) =>
      choice(
        seq(field("name", $._field_identifier), ":", $.type_expression, optional(seq("=", $.expression))),
        seq(field("name", $.private_field_identifier), "=", $.expression)
      ),

    config_declaration: ($) =>
      seq(field("name", $.identifier), "{", repeat(/[^}]/), "}", "."),

    type_parameters: ($) => seq("[", commaSep1($._type_parameter), "]"),

    callable_type_parameters: ($) =>
      seq("[", commaSepNoTrailing(choice(
        $.const_type_parameter,
        seq($._type_binder, optional($.trait_bounds))
      )), "]"),

    trait_bounds: ($) => seq(":", sep1($.type_expression, "+")),

    _type_parameter: ($) =>
      choice($._type_binder, $.const_type_parameter),

    _type_binder: ($) =>
      seq(optional(choice("+", "-")), choice(
        seq($.type_identifier, optional($.higher_kind_arity)),
        $.implication_type_parameter
      )),

    higher_kind_arity: ($) =>
      seq("[", commaSepNoTrailing(seq(optional(choice("+", "-")), "_")), "]"),

    const_type_parameter: ($) =>
      seq("const", field("name", $.type_identifier), ":", field("kind", choice("Int", "Bool", "Atom"))),

    implication_type_parameter: ($) =>
      seq($.type_identifier, optional($.higher_kind_arity), "=>", $.structural_evidence_shape),

    structural_evidence_shape: ($) =>
      seq("{", commaSep1($.implication_field), "}"),

    implication_field: ($) =>
      seq(field("name", $.identifier), ":", field("type", $._implication_type)),

    _implication_type: ($) =>
      choice($.structural_evidence_shape, $.type_expression),

    type_expression: ($) =>
      choice(
        $.type_identifier,
        $.qualified_identifier,
        $.generic_type,
        $.tuple_type,
        $.function_type,
        $.atom_type
      ),

    generic_type: ($) => seq($._type_name_ref, "[", commaSep1($.type_expression), "]"),

    tuple_type: ($) => seq("{", optional(commaSep1($.type_expression)), "}"),

    function_type: ($) => seq("(", optional(commaSep1($.type_expression)), ")", "->", $.type_expression),

    atom_type: ($) => seq("Atom", "[", $.string, "]"),

    record_expression: ($) =>
      seq($.type_identifier, "{", optional(commaSep1($.record_field)), "}"),

    record_field: ($) =>
      seq(field("name", $._field_identifier), ":", field("value", $.expression)),

    expression: ($) =>
      choice(
        $.record_expression,
        $.let_expression,
        $.refutable_expression,
        $.case_expression,
        $.if_expression,
        $.lambda_expression,
        $.binary_layout_expression,
        $.list_expression,
        $.method_call_expression,
        $.call_expression,
        $.field_expression,
        $.cast_expression,
        $.unary_expression,
        $.binary_expression,
        $.raw_block_expression,
        $.interpolation,
        $.qualified_identifier,
        $.private_field_identifier,
        $.identifier,
        $.type_identifier,
        $.number,
        $.string,
        $.atom_literal,
        seq("(", $.expression, ")")
      ),

    _list_element_expression: ($) =>
      choice(
        $.let_expression,
        $.case_expression,
        $.if_expression,
        $.lambda_expression,
        $.binary_layout_expression,
        $.list_expression,
        alias($._list_method_call_expression, $.method_call_expression),
        $.call_expression,
        alias($._list_field_expression, $.field_expression),
        alias($._list_cast_expression, $.cast_expression),
        alias($._list_unary_expression, $.unary_expression),
        alias($._list_binary_expression, $.binary_expression),
        $.raw_block_expression,
        $.interpolation,
        $.qualified_identifier,
        $.private_field_identifier,
        $.identifier,
        $.type_identifier,
        $.number,
        $.string,
        $.atom_literal,
        seq("(", $.expression, ")")
      ),

    _list_method_call_expression: ($) =>
      prec.left(
        14,
        seq(alias($._list_element_expression, $.expression), $._field_selector, $.arguments)
      ),

    _list_field_expression: ($) =>
      prec.left(
        13,
        seq(alias($._list_element_expression, $.expression), $._field_selector)
      ),

    _list_cast_expression: ($) =>
      prec.left(
        12,
        seq(alias($._list_element_expression, $.expression), "as", $.type_expression)
      ),

    _list_unary_expression: ($) =>
      prec(11, seq(choice("-", "not", "!", "~"), alias($._list_element_expression, $.expression))),

    _list_binary_expression: ($) =>
      choice(
        prec.left(2, seq(alias($._list_element_expression, $.expression), "or", alias($._list_element_expression, $.expression))),
        prec.left(3, seq(alias($._list_element_expression, $.expression), "and", alias($._list_element_expression, $.expression))),
        prec.left(4, seq(alias($._list_element_expression, $.expression), choice("==", "!=", ">=", "<=", ">", "<", "in"), alias($._list_element_expression, $.expression))),
        prec.left(6, seq(alias($._list_element_expression, $.expression), "^", alias($._list_element_expression, $.expression))),
        prec.left(7, seq(alias($._list_element_expression, $.expression), "&", alias($._list_element_expression, $.expression))),
        prec.left(8, seq(alias($._list_element_expression, $.expression), choice("<<", ">>"), alias($._list_element_expression, $.expression))),
        prec.left(9, seq(alias($._list_element_expression, $.expression), choice("+", "-", ".."), alias($._list_element_expression, $.expression))),
        prec.left(10, seq(alias($._list_element_expression, $.expression), choice("*", "/", "div", "rem"), alias($._list_element_expression, $.expression)))
      ),

    let_expression: ($) =>
      prec.dynamic(
        1,
        prec.right(3, seq(repeat1(seq("let", $.let_binding)), $.expression))
      ),

    let_binding: ($) =>
      seq(field("pattern", $.let_binding_pattern), "=", $.expression, ";"),

    let_binding_pattern: ($) => choice($.identifier, $.let_binding_tuple_pattern),

    let_binding_subpattern: ($) =>
      choice(
        $.identifier,
        "_",
        $.let_binding_tuple_pattern,
        seq("(", $.let_binding_subpattern, ")")
      ),

    let_binding_tuple_pattern: ($) =>
      seq(
        "{",
        $.let_binding_subpattern,
        ",",
        $.let_binding_subpattern,
        repeat(seq(",", $.let_binding_subpattern)),
        optional(","),
        "}"
      ),

    refutable_expression: ($) =>
      choice(
        prec.dynamic(
          2,
          prec.right(
            -1,
            seq(
            field("binding", alias($.bare_refutable_binding, $.refutable_binding)),
            ";",
            field("body", $.expression)
            )
          )
        ),
        prec.dynamic(
          2,
          prec.right(
            4,
          seq(
            "when",
            "{",
            field("binding", $.refutable_binding),
            repeat(seq(";", field("binding", $.refutable_binding))),
            optional(";"),
            "}",
            "else",
            "{",
            choice(
              seq(field("fallback", $.identifier), optional(";")),
              seq($._when_arm, repeat(seq(";", $._when_arm)), optional(";"))
            ),
            "}",
            ";",
            field("body", $.expression)
          )
          )
        )
      ),

    _when_arm: ($) => choice(alias($._explicit_arm, $.case_arm), $.forwarded_variant),

    _explicit_arm: ($) => seq($.pattern, optional($.guard_clause), "->", $.expression),

    forwarded_variant: ($) =>
      seq(
        $.type_identifier,
        optional(seq("(", optional(seq($.identifier, repeat(seq(",", $.identifier)), optional(","))), ")"))
      ),

    bare_refutable_binding: ($) =>
      prec(
        -1,
        seq(
          field("pattern", alias($.bare_refutable_pattern, $.pattern)),
          "<-",
          field("value", $.expression)
        )
      ),

    // String captures share the same lexical shape as interpolated strings.
    // Treat them as ordinary string patterns here; the compiler remains the
    // authority that distinguishes capture semantics after seeing `<-`.
    bare_refutable_pattern: ($) =>
      choice(
        $.tuple_pattern,
        $.list_pattern,
        $.map_pattern,
        $.record_pattern,
        $.binary_layout_pattern,
        $.constructor_pattern,
        $.identifier,
        $.type_identifier,
        $.private_field_identifier,
        $.atom_literal,
        "_",
        $.number,
        seq("-", alias(token(choice(...integerLiterals())), $.number)),
        $.string
      ),

    refutable_binding: ($) =>
      prec(
        -1,
        seq(field("pattern", $.pattern), "<-", field("value", $.expression))
      ),

    case_expression: ($) =>
      seq("case", $.expression, "{", repeat($.case_arm), "}"),

    case_arm: ($) => seq($.pattern, optional($.guard_clause), "->", $.expression, optional(";")),

    guard_clause: ($) => seq("where", $.expression),

    if_expression: ($) => seq("if", "{", repeat1($.case_arm), "}"),

    lambda_expression: ($) => seq($.parameters, "->", $.expression),

    binary_layout_expression: ($) =>
      seq(
        "Binary",
        "[",
        field("endian", $.binary_layout_endian),
        "]",
        "{",
        commaSep1($.binary_layout_field),
        "}"
      ),

    binary_layout_field: ($) =>
      seq(
        field("name", $.identifier),
        ":",
        field("descriptor", $.binary_layout_descriptor)
      ),

    list_expression: ($) =>
      seq(
        "[",
        optional(
          choice(
            $.list_comprehension_body,
            $.list_cons_body,
            commaSep1(alias($._list_element_expression, $.expression))
          )
        ),
        "]"
      ),

    list_comprehension_body: ($) =>
      seq(
        field("yield", alias($._list_element_expression, $.expression)),
        "|",
        $.comprehension_generator,
        repeat(seq(",", $.comprehension_clause))
      ),

    list_cons_body: ($) =>
      seq(
        field("head", alias($._list_element_expression, $.expression)),
        "|",
        field("tail", $.expression)
      ),

    comprehension_clause: ($) =>
      choice($.comprehension_generator, $.comprehension_filter),

    comprehension_generator: ($) =>
      seq(field("pattern", $.pattern), "<-", field("source", $.expression)),

    comprehension_filter: ($) => field("filter", $.expression),

    call_expression: ($) => seq($._name_ref, $.arguments),

    method_call_expression: ($) =>
      prec.left(14, seq($.expression, $._field_selector, $.arguments)),

    field_expression: ($) => prec.left(13, seq($.expression, $._field_selector)),

    cast_expression: ($) => prec.left(12, seq($.expression, "as", $.type_expression)),

    unary_expression: ($) => prec(11, seq(choice("-", "not", "!", "~"), $.expression)),

    binary_expression: ($) =>
      choice(
        prec.left(2, seq($.expression, "or", $.expression)),
        prec.left(3, seq($.expression, "and", $.expression)),
        prec.left(4, seq($.expression, choice("==", "!=", ">=", "<=", ">", "<", "in"), $.expression)),
        prec.left(5, seq($.expression, "|", $.expression)),
        prec.left(6, seq($.expression, "^", $.expression)),
        prec.left(7, seq($.expression, "&", $.expression)),
        prec.left(8, seq($.expression, choice("<<", ">>"), $.expression)),
        prec.left(9, seq($.expression, choice("+", "-", ".."), $.expression)),
        prec.left(10, seq($.expression, choice("*", "/", "div", "rem"), $.expression))
      ),

    raw_block_expression: ($) => choice(
      seq($.identifier, $._raw_block),
      seq(alias("sql", $.identifier), "[", $.type_expression, "]", $._sql_raw_block)
    ),

    _raw_block: ($) =>
      seq(
        "{",
        repeat(choice(
          $._raw_block,
          token(seq('"', repeat(choice(/[^"\\]/, seq("\\", choice(/[^\n]/, "\n")))), '"')),
          token(seq("'", repeat(choice(/[^'\\]/, seq("\\", choice(/[^\n]/, "\n")))), "'")),
          token(seq("\\", choice(/[^\n]/, "\n"))),
          token(prec(-1, /[^{}"'\\/]+/)),
          token(prec(-1, "/"))
        )),
        "}"
      ),

    arguments: ($) => seq("(", optional(commaSep1($.argument)), ")"),

    argument: ($) => choice($.expression, seq($.identifier, "=", $.expression)),

    pattern: ($) =>
      choice(
        $.string_pattern,
        $.tuple_pattern,
        $.list_pattern,
        $.map_pattern,
        $.record_pattern,
        $.binary_layout_pattern,
        $.constructor_pattern,
        $.identifier,
        $.type_identifier,
        $.private_field_identifier,
        $.atom_literal,
        "_",
        $.number,
        seq("-", alias(token(choice(...integerLiterals())), $.number)),
        $.string
      ),

    parameter_pattern: ($) =>
      choice(
        $.string_pattern,
        $.tuple_pattern,
        $.list_pattern,
        $.map_pattern,
        $.record_pattern,
        $.binary_layout_pattern,
        $.constructor_pattern,
        $.private_field_identifier,
        $.atom_literal,
        "_",
        $.number,
        seq("-", alias(token(choice(...integerLiterals())), $.number)),
        $.string
      ),

    tuple_pattern: ($) => seq("{", commaSep1($.pattern), "}"),

    list_pattern: ($) =>
      seq(
        "[",
        optional(choice(seq($.pattern, "|", $.pattern), commaSep1($.pattern))),
        "]"
      ),

    map_pattern: ($) => seq("{", commaSep1($.map_pattern_field), "}"),

    map_pattern_field: ($) => seq(field("name", $.identifier), ":", field("value", $.pattern)),

    record_pattern: ($) =>
      seq($.type_identifier, "{", optional(commaSep1($.map_pattern_field)), "}"),

    binary_layout_pattern: ($) =>
      seq(
        "Binary",
        "[",
        field("endian", $.binary_layout_endian),
        "]",
        "{",
        commaSep1($.binary_layout_field),
        "}"
      ),

    binary_layout_endian: () => choice("big", "little"),

    binary_layout_descriptor: ($) =>
      choice(
        seq(
          field("kind", $.binary_layout_descriptor_kind),
          "[",
          field("width", $.binary_layout_width),
          "]"
        ),
        choice("Utf8", "Rest")
      ),

    binary_layout_descriptor_kind: () => choice("UInt", "IntBits", "Bytes", "Bits"),

    binary_layout_width: () => choice(
      ...integerLiterals()
    ),

    constructor_pattern: ($) => seq($.type_identifier, "(", optional(commaSep1($.pattern)), ")"),

    interpolation: ($) =>
      seq(
        field("open", $.interpolation_start),
        field("content", $.expression),
        field("close", $.interpolation_end)
      ),

    interpolation_start: () => "${",

    interpolation_end: () => "}",

    template_element: ($) =>
      choice(
        seq(
          "<",
          field("open_tag", $.template_tag_name),
          repeat($.template_attribute),
          ">",
          repeat(choice($.template_element, $.template_text_interpolation, $.template_text)),
          "</",
          field("close_tag", $.template_tag_name),
          ">"
        ),
        seq(
          "<",
          field("tag", $.template_tag_name),
          repeat($.template_attribute),
          "/>"
        )
      ),

    template_tag_name: () => /[a-z][A-Za-z0-9-]*/,

    template_attribute: ($) =>
      seq(
        field("name", $.template_attribute_name),
        optional(seq("=", field("value", $.template_attribute_value)))
      ),

    template_attribute_name: () => /[a-z_:][A-Za-z0-9_:.\-]*/,

    template_attribute_value: ($) =>
      choice(
        seq(
          '"',
          repeat(choice($.template_attribute_interpolation, $.template_attribute_text)),
          '"'
        ),
        $.template_attribute_interpolation
      ),

    template_attribute_text: () => token.immediate(/[^"${]+/),

    template_attribute_interpolation: ($) =>
      seq(
        field("open", $.template_interpolation_start),
        field("content", $.expression),
        field("close", $.interpolation_end)
      ),

    template_text_interpolation: ($) =>
      seq(
        field("open", $.template_interpolation_start),
        field("content", $.expression),
        field("close", $.interpolation_end)
      ),

    template_interpolation_start: () => choice("${", "{"),

    template_text: () => token(prec(-1, /[^<${]+/)),

    string_pattern: () =>
      token(prec(1, /"([^"\\]|\\.)*\$\{[a-z_][A-Za-z0-9_]*(\s*:\s*[^}"\\]+)?\}([^"\\]|\\.)*"/)),

    atom_literal: ($) => seq("Atom", "[", $.string, "]"),

    qualified_identifier: () =>
      token(
        choice(
          /([a-z_][A-Za-z0-9_]*\.)+[A-Z][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)*/,
          /[A-Z][A-Za-z0-9_]*(\.[A-Za-z_][A-Za-z0-9_]*)+/
        )
      ),

    _name_ref: ($) => choice($.qualified_identifier, $.identifier, $.type_identifier),

    _type_name_ref: ($) => choice($.qualified_identifier, $.type_identifier),

    _field_identifier: ($) => choice($.identifier, $.private_field_identifier),

    _field_selector: ($) => choice($.field_identifier, $.private_field_selector),

    field_identifier: () => token(/\.[a-z_][A-Za-z0-9_]*/),

    private_field_selector: () => token(/\.#[a-z_][A-Za-z0-9_]*/),

    private_field_identifier: ($) => seq("#", $.identifier),

    pub_keyword: () => token(prec(1, "pub")),

    identifier: ($) => choice($._identifier_word, "sql"),

    _identifier_word: () => token(prec(-1, /[a-z_][A-Za-z0-9_]*/)),

    type_identifier: () => /[A-Z][A-Za-z0-9_]*/,

    number: () => choice(
      ...integerLiterals(),
      /[0-9](_?[0-9])*(\.[0-9](_?[0-9])*([eE][+-]?[0-9](_?[0-9])*)?|[eE][+-]?[0-9](_?[0-9])*)/
    ),

    string: ($) => choice($._interpolated_string, token(prec(-1, /"([^"\\]|\\.)*"/))),

    line_comment: () => token(seq("//", /.*/)),

    block_comment: () => token(seq("/*", /[^*]*\*+([^/*][^*]*\*+)*/, "/"))
  }
});

/**
 * Builds a comma-separated production.
 *
 * Inputs:
 * - `rule`: grammar rule accepted at each comma-separated position.
 *
 * Outputs:
 * - Tree-sitter rule matching one or more comma-separated values.
 *
 * Transformation:
 * - Reuses the common separator shape across imports, params, args, and types.
 */
function commaSep1(rule) {
  return seq(rule, repeat(seq(",", rule)), optional(","));
}

/** Builds a one-or-more separated production without a trailing separator. */
function sep1(rule, separator) {
  return seq(rule, repeat(seq(separator, rule)));
}

/**
 * Builds a comma-separated production without a trailing comma.
 *
 * Inputs:
 * - `rule`: grammar rule accepted at each comma-separated position.
 *
 * Outputs:
 * - Tree-sitter rule matching one or more comma-separated values.
 *
 * Transformation:
 * - Keeps clauses followed by `{` unambiguous when a comma would otherwise
 *   make the parser expect another item.
 */
function commaSepNoTrailing(rule) {
  return seq(rule, repeat(seq(",", rule)));
}

function integerLiterals() {
  return [
    /0b[01](_?[01])*/,
    /0o[0-7](_?[0-7])*/,
    /0x[0-9a-fA-F](_?[0-9a-fA-F])*/,
    /[0-9](_?[0-9])*/
  ];
}
