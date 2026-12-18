//! Offline privacy-contract tests for Ollama and speech-to-text egress.
//!
//! These tests exercise the shared disclosure API with pure values and
//! closures. They do not launch Ollama, resolve a hostname, or make a network
//! request.

use freefall_client_core::disclosure::{line, recipient, recipients};
use freefall_client_core::protocol::SessionCreated;

fn no_base_url(_: &str) -> Option<String> {
    None
}

fn session(provider: &str, decider: &str, stt: &str, voice_local: bool) -> SessionCreated {
    SessionCreated {
        session: "privacy-contract".into(),
        brain: "ws://127.0.0.1:8765/v1/session".into(),
        provider: Some(provider.into()),
        provider_local: None,
        decider: Some(decider.into()),
        stt: Some(stt.into()),
        frame_reuse: None,
        voice_local: Some(voice_local),
        owner_proof: None,
    }
}

#[test]
fn loopback_ollama_is_classified_as_local() {
    for base_url in [
        "http://127.0.0.1:11434/api",
        "http://[::1]:11434/api",
        "http://localhost:11434/api",
    ] {
        let lookup = |vendor: &str| (vendor == "ollama").then(|| base_url.to_owned());
        assert_eq!(
            recipient("ollama:qwen2.5vl:7b", &lookup),
            None,
            "loopback Ollama must stay local: {base_url}"
        );
    }
}

#[test]
fn remote_ollama_is_not_classified_as_local() {
    let lookup = |vendor: &str| (vendor == "ollama").then(|| "http://gpu-box.lan:11434/api".to_owned());

    assert_eq!(
        recipient("ollama:qwen2.5vl:7b", &lookup).as_deref(),
        Some("the Ollama server at gpu-box.lan")
    );
}

#[test]
fn disclosure_names_remote_ollama_as_the_recipient() {
    let created = session("ollama:qwen2.5vl:7b", "local", "off", true);
    let lookup = |vendor: &str| (vendor == "ollama").then(|| "http://gpu-box.lan:11434/api".to_owned());

    assert_eq!(recipients(&created, &lookup), ["the Ollama server at gpu-box.lan"]);
    assert_eq!(
        line(&created, &lookup),
        "hosted services the brain sends screen, text or audio to: \
         the Ollama server at gpu-box.lan (planner)"
    );
}

#[test]
fn hosted_stt_is_non_local_until_explicitly_switched_local() {
    let hosted = session("local", "local", "openai:gpt-4o-mini-transcribe", false);
    assert_eq!(recipients(&hosted, &no_base_url), ["OpenAI"]);
    assert!(line(&hosted, &no_base_url).contains("OpenAI (speech-to-text)"));

    let loopback_ollama = session("local", "local", "ollama:whisper", false);
    let lookup = |vendor: &str| (vendor == "ollama").then(|| "http://127.0.0.1:11434".to_owned());
    assert!(recipients(&loopback_ollama, &lookup).is_empty());

    let explicitly_local = session("local", "local", "openai:gpt-4o-mini-transcribe", true);
    assert!(recipients(&explicitly_local, &no_base_url).is_empty());
}
