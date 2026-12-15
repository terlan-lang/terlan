use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::commands::artifacts::SyntaxMarkdownInput;
use crate::terlan_html::HtmlNode;
use crate::terlan_syntax::SyntaxModuleOutput;
use crate::validation::static_output::validate_static_html_output;

use super::render_markdown::render_syntax_static_html_layout;
use super::{static_route_output_path, StaticMarkdownRoute, StaticSyntaxRenderError};

/// Fully encoded documentation artifacts, prepared before output is mutated.
#[derive(Debug)]
pub(super) struct DocsArtifacts {
    search_index: String,
    blog_index: Option<String>,
    blog_collections_index: Option<String>,
    blog_collection_pages: Vec<terl_docs::BlogCollectionPage>,
    blog_collection_layout: Option<String>,
    blog_collection_navigation: Option<terl_docs::PageNavigation>,
    navigation_index: String,
    page_navigation: BTreeMap<String, terl_docs::PageNavigation>,
    visible_routes: BTreeSet<String>,
}

/// Builds higher-level documentation artifacts from discovered Markdown pages.
///
/// Inputs:
/// - Validated static Markdown routes and their parsed frontend inputs.
///
/// Output:
/// - Encoded search and optional blog indexes, or a metadata error.
///
/// Transformation:
/// - Adapts compiler-owned Markdown nodes and page metadata to the
///   compiler-neutral `terl-docs` content model.
pub(super) fn build_docs_artifacts(
    routes: &[StaticMarkdownRoute],
    inputs: &[SyntaxMarkdownInput],
    policy: &terl_docs::ContentBuildPolicy,
) -> Result<DocsArtifacts, String> {
    let mut pages = Vec::with_capacity(routes.len());
    for route in routes {
        let input = inputs
            .iter()
            .find(|input| input.alias == route.alias)
            .ok_or_else(|| {
                format!(
                    "static Markdown route `{}` references unknown Markdown import `{}`",
                    route.path, route.alias
                )
            })?;
        pages.push(terl_docs::ContentPage {
            title: route
                .title
                .clone()
                .unwrap_or_else(|| fallback_page_title(&route.path)),
            navigation_title: input.metadata.nav_title.clone(),
            route: route.path.clone(),
            description: input.metadata.description.clone(),
            section: input.metadata.section.clone(),
            kind: terl_docs::ContentKind::parse(input.metadata.kind.as_deref())?,
            published_at: input.metadata.date.clone(),
            summary: input.metadata.summary.clone(),
            authors: input.metadata.authors.clone(),
            tags: input.metadata.tags.clone(),
            draft: input.metadata.draft,
            parent: input.metadata.parent.clone(),
            weight: input.metadata.weight,
            body_text: markdown_document_text(&input.document.nodes),
            headings: input
                .document
                .headings
                .iter()
                .map(|heading| terl_docs::ContentHeading {
                    level: heading.level,
                    title: heading.title.clone(),
                    id: heading.id.clone(),
                })
                .collect(),
        });
    }

    let visible_routes = pages
        .iter()
        .filter(|page| page.is_visible(policy))
        .map(|page| page.route.clone())
        .collect::<BTreeSet<_>>();
    let navigation = terl_docs::build_navigation(&pages, policy)?;
    let navigation_index = navigation
        .to_json()
        .map_err(|error| format!("failed to encode static navigation index: {error}"))?;
    let page_navigation = pages
        .iter()
        .filter(|page| page.is_visible(policy))
        .map(|page| {
            navigation
                .render_page(&page.route)
                .map(|rendered| (page.route.clone(), rendered))
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let search_index = terl_docs::build_search_index(&pages, policy)
        .map_err(|error| format!("failed to encode static search index: {error}"))?;
    let blog_index = terl_docs::build_blog_index(&pages, policy)?;
    let mut blog_collections = terl_docs::build_blog_collections(&pages, policy)?;
    let blog_root = pages
        .iter()
        .find(|page| page.route == "/blog" && page.is_visible(policy));
    let blog_collection_layout = if blog_root.is_some() && !blog_collections.pages.is_empty() {
        let layout = routes
            .iter()
            .find(|route| route.path == "/blog")
            .and_then(|route| route.layout.clone())
            .ok_or_else(|| {
                "blog root `/blog` requires a typed @page.layout to render generated collections"
                    .to_string()
            })?;
        Some(layout)
    } else {
        blog_collections.pages.clear();
        None
    };
    let blog_collections_index = (!blog_collections.pages.is_empty())
        .then(|| blog_collections.to_json())
        .transpose()
        .map_err(|error| format!("failed to encode static blog collections: {error}"))?;
    let blog_collection_navigation = blog_collection_layout
        .as_ref()
        .and_then(|_| page_navigation.get("/blog").cloned());
    Ok(DocsArtifacts {
        search_index,
        blog_index,
        blog_collections_index,
        blog_collection_pages: blog_collections.pages,
        blog_collection_layout,
        blog_collection_navigation,
        navigation_index,
        page_navigation,
        visible_routes,
    })
}

impl DocsArtifacts {
    /// Returns trusted navigation fragments for a discovered content route.
    pub(super) fn page_navigation(&self, route: &str) -> Option<&terl_docs::PageNavigation> {
        self.page_navigation.get(route)
    }

    /// Returns whether a content route is emitted in the selected build mode.
    pub(super) fn includes_route(&self, route: &str) -> bool {
        self.visible_routes.contains(route)
    }

    /// Returns generated blog collection pages rendered after Markdown routes.
    pub(super) fn blog_collection_pages(&self) -> &[terl_docs::BlogCollectionPage] {
        &self.blog_collection_pages
    }

    /// Returns the site-owned typed layout selected by the `/blog` root page.
    pub(super) fn blog_collection_layout(&self) -> Option<&str> {
        self.blog_collection_layout.as_deref()
    }

    /// Returns the blog-root navigation shell reused by generated collections.
    pub(super) fn blog_collection_navigation(&self) -> Option<&terl_docs::PageNavigation> {
        self.blog_collection_navigation.as_ref()
    }
}

/// Writes prepared documentation artifacts into static output.
///
/// Inputs:
/// - Static output directory and artifacts prepared before page rendering.
///
/// Output:
/// - Success after writing indexes and the search client, or a path-aware
///   filesystem error.
///
/// Transformation:
/// - Creates the namespaced browser asset directory and removes an obsolete
///   blog index when the current content set contains no posts.
pub(super) fn write_docs_artifacts(
    out_dir: &Path,
    artifacts: &DocsArtifacts,
) -> Result<(), String> {
    write_artifact(
        &out_dir.join("search-index.json"),
        artifacts.search_index.as_bytes(),
    )?;
    write_artifact(
        &out_dir.join("navigation.json"),
        artifacts.navigation_index.as_bytes(),
    )?;
    write_artifact(
        &out_dir.join("assets/terl-docs/search-policy.js"),
        terl_docs::SEARCH_POLICY_JS.as_bytes(),
    )?;
    write_artifact(
        &out_dir.join("assets/terl-docs/search.js"),
        terl_docs::SEARCH_CLIENT_JS.as_bytes(),
    )?;

    let blog_path = out_dir.join("blog-index.json");
    if let Some(blog_index) = &artifacts.blog_index {
        write_artifact(&blog_path, blog_index.as_bytes())?;
    } else if blog_path.exists() {
        fs::remove_file(&blog_path).map_err(|error| {
            format!(
                "failed to remove stale static docs artifact `{}`: {error}",
                blog_path.display()
            )
        })?;
    }
    let collections_path = out_dir.join("blog-collections.json");
    if let Some(index) = &artifacts.blog_collections_index {
        write_artifact(&collections_path, index.as_bytes())?;
    } else if collections_path.exists() {
        fs::remove_file(&collections_path).map_err(|error| {
            format!(
                "failed to remove stale static docs artifact `{}`: {error}",
                collections_path.display()
            )
        })?;
    }
    Ok(())
}

/// Renders generated blog collections through the site's typed `/blog` layout.
pub(super) fn write_blog_collection_pages(
    out_dir: &Path,
    artifacts: &DocsArtifacts,
    module: &SyntaxModuleOutput,
    templates: &BTreeMap<String, crate::terlan_html::HtmlTemplate>,
    base_path: Option<&str>,
    validate_output: bool,
) -> Result<(), String> {
    remove_stale_blog_collection_pages(out_dir, artifacts)?;
    let Some(layout) = artifacts.blog_collection_layout() else {
        return Ok(());
    };
    let mut navigation = artifacts
        .blog_collection_navigation()
        .cloned()
        .unwrap_or_default();
    navigation.pagination_html.clear();
    navigation.toc_html.clear();

    for page in artifacts.blog_collection_pages() {
        let mut html = render_syntax_static_html_layout(
            module,
            templates,
            layout,
            Some(&page.title),
            &page.children_html,
            Some(&navigation),
        )
        .map_err(|error| match error {
            StaticSyntaxRenderError::Invalid(message) => message,
        })?;
        if let Some(base_path) = base_path {
            html = crate::terlan_html::qualify_html_fragment_links(
                &html,
                &format!("{}/", page.route.trim_matches('/')),
            );
            html = crate::terlan_html::inject_html_base_path(&html, base_path);
        }
        let target = out_dir.join(static_route_output_path(&page.route)?);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "failed to create generated blog directory `{}`: {error}",
                    parent.display()
                )
            })?;
        }
        if validate_output {
            validate_static_html_output(&html, &target)?;
        }
        write_artifact(&target, html.as_bytes())?;
    }
    Ok(())
}

fn remove_stale_blog_collection_pages(
    out_dir: &Path,
    artifacts: &DocsArtifacts,
) -> Result<(), String> {
    let index_path = out_dir.join("blog-collections.json");
    let Ok(encoded) = fs::read_to_string(&index_path) else {
        return Ok(());
    };
    let previous: serde_json::Value = serde_json::from_str(&encoded).map_err(|error| {
        format!(
            "failed to decode existing blog collections `{}`: {error}",
            index_path.display()
        )
    })?;
    let current = artifacts
        .blog_collection_pages()
        .iter()
        .map(|page| page.route.as_str())
        .collect::<BTreeSet<_>>();
    for url in previous["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|page| page["url"].as_str())
    {
        let route = format!("/{}", url.trim_matches('/'));
        if current.contains(route.as_str()) {
            continue;
        }
        if !route.starts_with("/blog/archive")
            && !route.starts_with("/blog/tags/")
            && !route.starts_with("/blog/authors/")
        {
            return Err(format!(
                "existing blog collection index contains unmanaged route `{route}`"
            ));
        }
        let target = out_dir.join(static_route_output_path(&route)?);
        if target.is_file() {
            fs::remove_file(&target).map_err(|error| {
                format!(
                    "failed to remove stale generated blog page `{}`: {error}",
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

fn write_artifact(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            format!(
                "failed to create static docs output directory `{}`: {error}",
                parent.display()
            )
        })?;
    }
    fs::write(path, bytes).map_err(|error| {
        format!(
            "failed to write static docs artifact `{}`: {error}",
            path.display()
        )
    })
}

fn fallback_page_title(route: &str) -> String {
    let segment = route
        .trim_matches('/')
        .rsplit('/')
        .next()
        .filter(|segment| !segment.is_empty())
        .unwrap_or("Home");
    segment
        .split(['-', '_'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn markdown_document_text(nodes: &[HtmlNode]) -> String {
    let mut text = String::new();
    collect_node_text(nodes, &mut text);
    text
}

fn collect_node_text(nodes: &[HtmlNode], out: &mut String) {
    for node in nodes {
        match node {
            HtmlNode::Text(text) => {
                out.push_str(text);
                out.push(' ');
            }
            HtmlNode::Element(element) => collect_node_text(&element.children, out),
            HtmlNode::Comment(_) | HtmlNode::Doctype(_) | HtmlNode::Slot(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "docs_artifacts_test.rs"]
mod docs_artifacts_test;
