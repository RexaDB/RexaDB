use gpui::{img, px, svg, AnyElement, IntoElement, Styled};

use crate::Tokens;

/// Monochrome database provider marks shared by the connection screens and studio.
pub fn database_provider_mark(provider: &str, size: f32, tokens: &Tokens) -> Option<AnyElement> {
    let path = match provider {
        "spacetimedb" => "brand/spacetimedb.svg",
        "d1" | "cloudflare" | "cloudflare-d1" | "starbase" | "starbasedb" => "providers/cloudflare.svg",
        _ => return None,
    };
    Some(monochrome_mark(path, size, tokens))
}

fn monochrome_mark(path: &'static str, size: f32, tokens: &Tokens) -> AnyElement {
    svg()
        .path(path)
        .size(px(size))
        .flex_shrink_0()
        .text_color(tokens.foreground)
        .into_any_element()
}

/// Renders monochrome AI provider marks in the active theme's foreground.
/// Full-color marks use the original asset.
pub fn ai_provider_logo(provider: &str, size: f32, tokens: &Tokens) -> Option<AnyElement> {
    let (path, monochrome) = match provider {
        "openai" | "openai-codex" => ("providers/openai.svg", true),
        "anthropic" => ("providers/anthropic_black.svg", true),
        "google" => ("providers/google.svg", false),
        "openrouter" => ("providers/openrouter_light.svg", true),
        "trustedrouter" => ("providers/trustedrouter.svg", true),
        "kilo" => ("providers/kilo.svg", true),
        "ollama" => ("providers/ollama-logo-black-light-svg.svg", true),
        "amazon-bedrock" => ("providers/amazonaws.svg", true),
        "azure-openai-responses" => ("providers/microsoftazure.svg", true),
        "cloudflare-ai-gateway" | "cloudflare-workers-ai" => ("providers/cloudflare.svg", true),
        "deepseek" => ("providers/deepseek.svg", true),
        "github-copilot" => ("providers/githubcopilot.svg", true),
        "google-vertex" => ("providers/googlecloud.svg", true),
        "huggingface" => ("providers/huggingface.svg", true),
        "kimi-coding" => ("providers/kimi.svg", true),
        "minimax" | "minimax-cn" => ("providers/minimax.svg", true),
        "mistral" => ("providers/mistralai.svg", true),
        "moonshotai" | "moonshotai-cn" => ("providers/moonshotai.svg", true),
        "nvidia" => ("providers/nvidia.svg", true),
        "opencode" | "opencode-go" => ("providers/opencode.svg", true),
        "qwen-token-plan" | "qwen-token-plan-cn" | "qwen-token-plan-individual" => ("providers/qwen.svg", true),
        "vercel-ai-gateway" => ("providers/vercel.svg", true),
        "xiaomi" | "xiaomi-token-plan-ams" | "xiaomi-token-plan-cn" | "xiaomi-token-plan-sgp" => ("providers/xiaomi.svg", true),
        "ant-ling" => ("providers/antling.png", false),
        "baseten" => ("providers/baseten.png", false),
        "cerebras" => ("providers/cerebras.png", false),
        "fireworks" => ("providers/fireworks.png", false),
        "groq" => ("providers/groq.png", false),
        "together" => ("providers/together.png", false),
        "xai" => ("providers/xai.png", false),
        "zai" | "zai-coding-cn" => ("providers/zai.png", false),
        _ => return None,
    };
    Some(if monochrome {
        monochrome_mark(path, size, tokens)
    } else {
        img(path).size(px(size)).flex_shrink_0().into_any_element()
    })
}
