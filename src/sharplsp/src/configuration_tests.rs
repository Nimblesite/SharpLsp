//! Resolution contract tests. Implements [CONFIG-RESOLUTION], [CONFIG-DEBUG-EXCEPTIONS].
use super::*;
// Assertions intentionally fail tests; the Result carries fixture I/O errors.
#[expect(
    clippy::panic_in_result_fn,
    reason = "test assertions intentionally fail while Result carries fixture I/O errors"
)]
#[expect(
    clippy::indexing_slicing,
    reason = "serde_json Value indexing returns Null for absent fields, not a panic"
)]
mod contract {
    use super::*;

    // Implements [TEST-BUILD-CONFIGURATION], [CONFIG-RESOLUTION].
    #[test]
    fn test_build_configuration_defaults_to_debug_and_resolves_overrides() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let defaults = resolve(dir.path(), None, &json!({}), json!({}))?;
        assert_eq!(defaults["testing"]["configuration"], "Debug");
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[testing]\nconfiguration = 'Release'\n",
        )?;
        assert_eq!(
            resolve(dir.path(), None, &json!({}), json!({}))?["testing"]["configuration"],
            "Release"
        );
        let client = json!({"testing":{"configuration":"Checked"}});
        assert_eq!(
            resolve(dir.path(), None, &client, json!({}))?["testing"]["configuration"],
            "Checked"
        );
        assert_eq!(
            resolve(
                dir.path(),
                None,
                &client,
                json!({"testing":{"configuration":"Debug"}})
            )?["testing"]["configuration"],
            "Debug"
        );
        Ok(())
    }

    // Implements [TEST-BUILD-CONFIGURATION]: reject empty and injected MSBuild values.
    #[test]
    fn test_build_configuration_rejects_invalid_values_atomically() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Configuration::new(dir.path().to_path_buf());
        config.update(&json!({"sharplsp":{"testing":{"configuration":"Release"}}}))?;
        for invalid in ["", " ", "Debug;Optimize=true", "Debug\n", "Debug,Release"] {
            assert!(
                config
                    .update(&json!({"sharplsp":{"testing":{"configuration":invalid}}}))
                    .is_err()
            );
            assert_eq!(config.client["testing"]["configuration"], "Release");
        }
        config.update(&json!({"sharplsp":{}}))?;
        assert_eq!(
            resolve(
                dir.path(),
                None,
                &config.client,
                json!({"testing":{"configuration":"Debug"}})
            )?["testing"]["configuration"],
            "Debug"
        );
        Ok(())
    }

    #[test]
    fn client_overrides_are_atomic_and_session_overrides_take_precedence() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Configuration::new(dir.path().to_path_buf());
        config.update(&json!({"sharplsp":{"debug":{"exceptions":{"break_on":"all"}}}}))?;
        assert!(
            config
                .update(&json!({"sharplsp":{"debug":{"exceptions":{"break_on":"invalid"}}}}))
                .is_err()
        );
        assert_eq!(config.client["debug"]["exceptions"]["break_on"], "all");
        let effective = resolve(
            dir.path(),
            None,
            &config.client,
            json!({"debug":{"exceptions":{"break_on":"unhandled"}}}),
        )?;
        assert_eq!(effective["debug"]["exceptions"]["break_on"], "unhandled");
        config.update(&json!({"sharplsp":{}}))?;
        assert_eq!(config.client, json!({}));
        Ok(())
    }

    #[test]
    fn nested_workspaces_resolve_independently_and_deletion_restores_parent() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let nested = dir.path().join("nested");
        std::fs::create_dir(&nested)?;
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[debug.exceptions]\nbreak_on = 'all'\n",
        )?;
        let file = nested.join("sharplsp.toml");
        std::fs::write(&file, "[debug.exceptions]\nbreak_on = 'unhandled'\n")?;
        assert_eq!(
            resolve(&nested, None, &json!({}), json!({}))?["debug"]["exceptions"]["break_on"],
            "unhandled"
        );
        assert_eq!(
            resolve(dir.path(), None, &json!({}), json!({}))?["debug"]["exceptions"]["break_on"],
            "all"
        );
        std::fs::remove_file(file)?;
        assert_eq!(
            resolve(&nested, None, &json!({}), json!({}))?["debug"]["exceptions"]["break_on"],
            "all"
        );
        Ok(())
    }

    #[test]
    fn layers_preserve_unspecified_values_and_replace_arrays() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let user = dir.path().join("user.toml");
        std::fs::write(
            &user,
            "[debug.exceptions]\nbreak_on = 'all'\nignore = ['System.Exception']\n",
        )?;
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[debug.exceptions]\nexternal_code = 'user-boundary'\n",
        )?;
        let config = resolve(
            dir.path(),
            Some(&user),
            &json!({}),
            json!({"debug":{"exceptions":{"ignore":[]}}}),
        )?;
        assert_eq!(config["debug"]["exceptions"]["break_on"], "all");
        assert_eq!(
            config["debug"]["exceptions"]["external_code"],
            "user-boundary"
        );
        assert_eq!(config["debug"]["exceptions"]["ignore"], json!([]));
        assert_eq!(config["debug"]["exceptions"]["just_my_code"], true);
        assert_eq!(config["server"]["debounce_ms"], 150);
        Ok(())
    }

    #[test]
    fn edits_are_read_and_invalid_configuration_is_not_silently_ignored() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("sharplsp.toml");
        std::fs::write(&file, "[debug.exceptions]\nbreak_on = 'all'\n")?;
        assert_eq!(
            resolve(dir.path(), None, &json!({}), json!({}))?["debug"]["exceptions"]["break_on"],
            "all"
        );
        std::fs::write(&file, "[debug.exceptions]\nbreak_on = 'unhandled'\n")?;
        assert_eq!(
            resolve(dir.path(), None, &json!({}), json!({}))?["debug"]["exceptions"]["break_on"],
            "unhandled"
        );
        std::fs::write(&file, "[debug.exceptions]\nbreak_on = 'typo'\n")?;
        assert!(resolve(dir.path(), None, &json!({}), json!({})).is_err());
        Ok(())
    }

    #[test]
    fn unknown_keys_and_invalid_exception_filters_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for overlay in [
            json!({"debug":{"exception":{}}}),
            json!({"debug":{"exceptions":{"just_my_code":"false"}}}),
            json!({"debug":{"exceptions":{"ignore":["!System.Exception"]}}}),
            json!({"debug":{"exceptions":{"ignore":["System.Exception System.Other"]}}}),
        ] {
            assert!(resolve(dir.path(), None, &json!({}), overlay).is_err());
        }
        Ok(())
    }

    /// The `[profiler]` block the 0.25 docs published must keep loading: its retired
    /// trace and counter defaults are dropped, never echoed, and never fail startup.
    #[test]
    fn retired_profiler_keys_load_and_are_dropped() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[profiler]\nmax_concurrent_sessions = 3\ndefault_trace_duration = 30\n\
             default_trace_format = \"speedscope\"\n\
             default_counter_providers = [\"System.Runtime\"]\n\
             default_counter_interval = 1\noutput_directory = \"traces\"\n",
        )?;
        let profiler = resolve(dir.path(), None, &json!({}), json!({}))?["profiler"].clone();
        assert_eq!(profiler["max_concurrent_sessions"], 3);
        assert_eq!(profiler["output_directory"], "traces");
        assert_eq!(
            profiler.as_object().map(serde_json::Map::len),
            Some(2),
            "{profiler}"
        );
        let mut config = Configuration::new(dir.path().to_path_buf());
        config.update(&json!({"sharplsp":{"profiler":{"default_counter_interval":2}}}))?;
        assert_eq!(config.client["profiler"]["default_counter_interval"], 2);
        let overlay = json!({"profiler":{"default_trace_seconds":30}});
        assert!(resolve(dir.path(), None, &json!({}), overlay).is_err());
        Ok(())
    }

    #[test]
    fn lsp_resolution_uses_scope_and_rejects_non_file_uris() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[debug.exceptions]\nbreak_on = 'all'\n",
        )?;
        let config = Configuration::new(dir.path().to_path_buf());
        let (server, client) = Connection::memory();
        config.respond(
            Request::new(1.into(), "sharplsp/configuration".into(), json!({})),
            &server,
        )?;
        let Message::Response(response) = client.receiver.recv()? else {
            anyhow::bail!("expected response");
        };
        let response = serde_json::to_value(response)?;
        assert!(response.get("error").is_none());
        assert_eq!(response["result"]["debug"]["exceptions"]["break_on"], "all");
        assert!(
            config
                .effective(ResolveParams {
                    scope_uri: Some("https://example.com".into()),
                    overrides: None
                })
                .is_err()
        );
        Ok(())
    }

    /// Editor settings sent as `initializationOptions` apply before any
    /// workspace opens, over `sharplsp.toml`; invalid options are dropped
    /// whole, leaving the file's values. [SHARPLSP-ARCHITECTURE-PROJECTS-SOLUTION-PATH]
    #[test]
    fn initialization_options_layer_over_toml_and_invalid_ones_are_dropped() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join("sharplsp.toml"),
            "[csharp]\nsolution_path = 'from/toml.sln'\n[server]\ndebounce_ms = 300\n",
        )?;
        let root = dir.path().to_path_buf();

        let chosen = json!({"sharplsp":{"csharp":{"solution_path":"from/editor.sln"}}});
        let config = Configuration::initialized(root.clone(), Some(&chosen)).config()?;
        assert_eq!(config.csharp.solution_path, "from/editor.sln");
        assert_eq!(config.server.debounce_ms, 300, "the file's other keys stay");
        assert!(config.csharp.enabled, "defaults fill the rest");

        let invalid = json!({"sharplsp":{"csharp":{"no_such_key":true}}});
        let config = Configuration::initialized(root.clone(), Some(&invalid)).config()?;
        assert_eq!(config.csharp.solution_path, "from/toml.sln");
        assert_eq!(config.server.debounce_ms, 300);

        let picker_only = json!({"solutionPicker": true});
        let config = Configuration::initialized(root.clone(), Some(&picker_only)).config()?;
        assert_eq!(config.csharp.solution_path, "from/toml.sln");
        let config = Configuration::initialized(root, None).config()?;
        assert_eq!(config.csharp.solution_path, "from/toml.sln");
        Ok(())
    }
}
