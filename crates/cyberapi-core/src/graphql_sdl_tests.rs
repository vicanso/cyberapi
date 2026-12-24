use super::*;
use crate::graphql_schema::{Schema, complete};

#[test]
fn parses_types_interfaces_unions_enums_inputs_scalars_extensions_and_directives() {
    let sdl = r#"
        schema {
          query: RootQuery
          mutation: Mutation
          subscription: Subscription
        }

        directive @auth(role: Role = ADMIN) on FIELD_DEFINITION

        "Custom ISO timestamp"
        scalar DateTime @specifiedBy(url: "https://scalars.graphql.org/andimarek/date-time")

        enum Role {
          "Full access"
          ADMIN
          GUEST
        }

        interface Node {
          id: ID!
        }

        """
        A registered user.
        Supports teams and posts.
        """
        type User implements Node {
          id: ID!
          name: String!
          role: Role
          createdAt: DateTime
          friends(limit: Int = 10, role: Role = GUEST, filter: UserFilter): [User!]!
        }

        input UserFilter {
          name: String = "alice"
          roles: [Role!] = [ADMIN, GUEST]
        }

        union SearchResult = User

        type RootQuery {
          "Look up a user by ID"
          user(id: ID!, includeInactive: Boolean = false): User @auth(role: ADMIN)
          search(query: String!): [SearchResult!]!
        }

        extend type RootQuery {
          ping: String!
        }

        type Mutation {
          renameUser(id: ID!, name: String!): User
        }

        type Subscription {
          userUpdated(id: ID!): User
        }
    "#;

    let schema = Schema::from_sdl(sdl).expect("valid SDL");
    assert_eq!(schema.query.as_deref(), Some("RootQuery"));
    assert_eq!(schema.mutation.as_deref(), Some("Mutation"));
    assert_eq!(schema.subscription.as_deref(), Some("Subscription"));

    let query = schema.types.get("RootQuery").expect("RootQuery");
    assert_eq!(query.fields.len(), 3, "includes extend type RootQuery field");
    assert_eq!(query.fields[0].description, "Look up a user by ID");
    assert_eq!(query.fields[0].args[0].type_ref.display, "ID!");
    assert_eq!(query.fields[2].name, "ping");

    let user = schema.types.get("User").expect("User");
    assert_eq!(user.kind, "OBJECT");
    assert_eq!(user.description, "A registered user.\nSupports teams and posts.");
    assert_eq!(user.fields[4].type_ref.display, "[User!]!");
    assert_eq!(user.fields[4].type_ref.named, "User");

    let node = schema.types.get("Node").expect("Node");
    assert_eq!(node.kind, "INTERFACE");
    assert_eq!(node.possible_types, vec!["User"]);

    let union_def = schema.types.get("SearchResult").expect("SearchResult");
    assert_eq!(union_def.kind, "UNION");
    assert_eq!(union_def.possible_types, vec!["User"]);

    let role = schema.types.get("Role").expect("Role");
    assert_eq!(role.kind, "ENUM");
    assert_eq!(
        role.enum_values,
        vec![("ADMIN".into(), "Full access".into()), ("GUEST".into(), String::new())]
    );

    let input = schema.types.get("UserFilter").expect("UserFilter");
    assert_eq!(input.kind, "INPUT_OBJECT");
    assert_eq!(input.input_fields.len(), 2);

    // Autocomplete works directly off an SDL-parsed Schema.
    let completions = complete(&schema, "{ us", 4);
    assert!(completions.items.iter().any(|item| item.label == "user"));
    let args = complete(&schema, "{ user { friends(role: ", 23);
    assert!(args.items.iter().any(|item| item.label == "ADMIN"));
}

#[test]
fn defaults_query_mutation_subscription_when_schema_block_is_omitted() {
    let sdl = "type Query { hello: String }\ntype Mutation { bye: Boolean }";
    let schema = Schema::from_sdl(sdl).expect("default roots");
    assert_eq!(schema.query.as_deref(), Some("Query"));
    assert_eq!(schema.mutation.as_deref(), Some("Mutation"));
    assert_eq!(schema.subscription, None);
}

#[test]
fn is_sdl_rejects_non_sdl_documents_and_executable_queries() {
    assert!(is_sdl("type Query { ok: Boolean }"));
    assert!(is_sdl("\u{feff}\"docs\"\nscalar DateTime"));
    assert!(!is_sdl(""));
    assert!(!is_sdl("query GetUser { user { id } }"));
    assert!(!is_sdl("mutation Update { save }"));
    assert!(!is_sdl("openapi: 3.0.3\npaths: {}"));
    assert!(!is_sdl("type: object\nproperties: {}"));
    assert!(!is_sdl("POST https://api.test/graphql\n\n{ ok }"));
    assert!(!is_sdl("curl https://api.test/graphql"));
    assert!(!is_sdl(r#"{"query": "{ ok }"}"#));
    assert!(!is_sdl("hello world"));
}
