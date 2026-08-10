use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use virlang::{CompileOptions, LanguageProfile};

use crate::{
    client::{Topology, VirgildClient},
    model::{ComponentDraft, Deployment, SubsystemDraft, list},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Components,
    Subsystems,
    Deployments,
    Topology,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub label: &'static str,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorKind {
    Component,
    Subsystem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub kind: EditorKind,
    pub fields: Vec<Field>,
    pub focused: usize,
}

pub struct App {
    pub screen: Screen,
    pub components: Vec<ComponentDraft>,
    pub subsystems: Vec<SubsystemDraft>,
    pub deployments: Vec<Deployment>,
    pub topology: Option<Topology>,
    client: Option<VirgildClient>,
    pub selected: usize,
    pub editor: Option<Editor>,
    pub status: String,
    pub status_error: bool,
    pub quit: bool,
}

impl App {
    pub fn from_environment() -> Self {
        let client = std::env::var("DEVIR_VIRGILD_URL")
            .ok()
            .and_then(|url| VirgildClient::new(url).ok());
        let mut app = Self::demo();
        if client.is_some() {
            app.status = "Connected to Virgild · publications are immutable".into();
        }
        app.client = client;
        app
    }

    pub fn demo() -> Self {
        Self {
            screen: Screen::Components,
            components: vec![ComponentDraft {
                id: "virgil.extract.budget".into(),
                version: "1.0.0".into(),
                abi: "virgil:vact@1.0.0".into(),
                accepts: vec!["document.raw".into()],
                emits: vec!["fact.candidate".into()],
            }],
            subsystems: vec![SubsystemDraft {
                id: "municipal-finance".into(),
                version: "1.0.0".into(),
                scope: "tenant".into(),
                document_types: vec!["municipal-budget".into()],
                components: vec!["virgil.extract.budget".into()],
            }],
            deployments: vec![],
            topology: None,
            client: None,
            selected: 0,
            editor: None,
            status: "Development workspace · nothing here is part of runtime".into(),
            status_error: false,
            quit: false,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> anyhow::Result<()> {
        if self.editor.is_some() {
            if let Err(error) = self.editor_key(key) {
                self.status = error.to_string();
                self.status_error = true;
            }
            return Ok(());
        }
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Char('1') => self.switch(Screen::Components),
            KeyCode::Char('2') => self.switch(Screen::Subsystems),
            KeyCode::Char('3') => self.switch(Screen::Deployments),
            KeyCode::Char('4') => self.show_topology(),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Char('n') => self.new_draft(),
            KeyCode::Char('e') | KeyCode::Enter => self.edit_selected(),
            KeyCode::Char('d') if self.screen == Screen::Subsystems => self.deploy_selected(),
            _ => {}
        }
        Ok(())
    }

    fn editor_key(&mut self, key: KeyEvent) -> anyhow::Result<()> {
        if key.code == KeyCode::Esc {
            self.editor = None;
            self.status = "Draft changes discarded".into();
            return Ok(());
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.save_editor();
        }
        let editor = self.editor.as_mut().expect("checked");
        match key.code {
            KeyCode::Tab | KeyCode::Down => {
                editor.focused = (editor.focused + 1) % editor.fields.len()
            }
            KeyCode::BackTab | KeyCode::Up => {
                editor.focused = editor
                    .focused
                    .checked_sub(1)
                    .unwrap_or(editor.fields.len() - 1)
            }
            KeyCode::Backspace => {
                editor.fields[editor.focused].value.pop();
            }
            KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                editor.fields[editor.focused].value.push(character)
            }
            _ => {}
        }
        Ok(())
    }

    fn switch(&mut self, screen: Screen) {
        self.screen = screen;
        self.selected = 0;
    }
    fn count(&self) -> usize {
        match self.screen {
            Screen::Components => self.components.len(),
            Screen::Subsystems => self.subsystems.len(),
            Screen::Deployments => self.deployments.len(),
            Screen::Topology => self.topology.as_ref().map_or(0, |value| value.nodes.len()),
        }
    }
    fn move_selection(&mut self, delta: isize) {
        let count = self.count();
        if count > 0 {
            self.selected = self.selected.saturating_add_signed(delta).min(count - 1);
        }
    }

    fn new_draft(&mut self) {
        self.editor = match self.screen {
            Screen::Components => Some(Editor::component(None)),
            Screen::Subsystems => Some(Editor::subsystem(None)),
            Screen::Deployments => None,
            Screen::Topology => None,
        };
    }

    fn edit_selected(&mut self) {
        self.editor = match self.screen {
            Screen::Components => self
                .components
                .get(self.selected)
                .cloned()
                .map(|draft| Editor::component(Some(draft))),
            Screen::Subsystems => self
                .subsystems
                .get(self.selected)
                .cloned()
                .map(|draft| Editor::subsystem(Some(draft))),
            Screen::Deployments => None,
            Screen::Topology => None,
        };
    }

    fn save_editor(&mut self) -> anyhow::Result<()> {
        let editor = self.editor.clone().expect("editor exists");
        match editor.kind {
            EditorKind::Component => {
                let draft = ComponentDraft {
                    id: editor.fields[0].value.clone(),
                    version: editor.fields[1].value.clone(),
                    abi: editor.fields[2].value.clone(),
                    accepts: list(&editor.fields[3].value),
                    emits: list(&editor.fields[4].value),
                };
                anyhow::ensure!(
                    !draft.id.is_empty() && !draft.version.is_empty() && !draft.abi.is_empty(),
                    "component identity fields are required"
                );
                upsert(&mut self.components, draft, |value| &value.id);
            }
            EditorKind::Subsystem => {
                let draft = SubsystemDraft {
                    id: editor.fields[0].value.clone(),
                    version: editor.fields[1].value.clone(),
                    scope: editor.fields[2].value.clone(),
                    document_types: list(&editor.fields[3].value),
                    components: list(&editor.fields[4].value),
                };
                draft.source(&self.components).and_then(|source| {
                    virlang::compile(&source, CompileOptions::system(LanguageProfile::Virgil))
                        .map(|_| ())
                        .map_err(Into::into)
                })?;
                upsert(&mut self.subsystems, draft, |value| &value.id);
            }
        }
        self.editor = None;
        self.status = "Draft saved and validated".into();
        self.status_error = false;
        Ok(())
    }

    fn deploy_selected(&mut self) {
        let result = self
            .subsystems
            .get(self.selected)
            .ok_or_else(|| anyhow::anyhow!("no subsystem selected"))
            .and_then(|draft| {
                let source = draft.source(&self.components)?;
                let manifest =
                    virlang::compile(&source, CompileOptions::system(LanguageProfile::Virgil))?;
                let bytes = serde_json::to_vec(&manifest)?;
                let mut deployment = Deployment {
                    ordinal: self.deployments.len() as u64 + 1,
                    subsystem_id: draft.id.clone(),
                    source_digest: manifest.source_digest,
                    manifest_digest: format!("blake3:{}", blake3::hash(&bytes).to_hex()),
                    source,
                    deployment_id: None,
                    status: "local snapshot".into(),
                };
                if let Some(client) = &self.client {
                    let publication = client.publish(&deployment.source)?;
                    let requested =
                        client.deploy(&publication.manifest.blake3, "development", "default")?;
                    deployment.source_digest = publication.source.blake3;
                    deployment.manifest_digest = publication.manifest.blake3;
                    deployment.deployment_id = Some(requested.deployment_id);
                    deployment.status = "requested".into();
                }
                Ok(deployment)
            });
        match result {
            Ok(deployment) => {
                self.deployments.push(deployment);
                self.screen = Screen::Deployments;
                self.selected = self.deployments.len() - 1;
                self.status = if self.client.is_some() {
                    "Published immutably; deployment request committed to the outbox"
                } else {
                    "Immutable local deployment snapshot created"
                }
                .into();
                self.status_error = false;
            }
            Err(error) => {
                self.status = error.to_string();
                self.status_error = true;
            }
        }
    }

    fn show_topology(&mut self) {
        let result = self
            .deployments
            .get(self.selected)
            .ok_or_else(|| anyhow::anyhow!("select a deployment before opening topology"))
            .and_then(|deployment| {
                self.client
                    .as_ref()
                    .ok_or_else(|| {
                        anyhow::anyhow!("set DEVIR_VIRGILD_URL to query Postgres-backed topology")
                    })
                    .and_then(|client| client.topology(&deployment.manifest_digest))
            });
        match result {
            Ok(topology) => {
                self.topology = Some(topology);
                self.screen = Screen::Topology;
                self.selected = 0;
                self.status = "Topology loaded from Virgild's Postgres catalog".into();
                self.status_error = false;
            }
            Err(error) => {
                self.status = error.to_string();
                self.status_error = true;
            }
        }
    }
}

impl Editor {
    fn component(value: Option<ComponentDraft>) -> Self {
        let value = value.unwrap_or(ComponentDraft {
            id: String::new(),
            version: "0.1.0".into(),
            abi: "virgil:vact@1.0.0".into(),
            accepts: vec![],
            emits: vec![],
        });
        Self {
            kind: EditorKind::Component,
            focused: 0,
            fields: vec![
                Field {
                    label: "Component ID",
                    value: value.id,
                },
                Field {
                    label: "Version",
                    value: value.version,
                },
                Field {
                    label: "ABI",
                    value: value.abi,
                },
                Field {
                    label: "Accepts (comma separated)",
                    value: value.accepts.join(", "),
                },
                Field {
                    label: "Emits (comma separated)",
                    value: value.emits.join(", "),
                },
            ],
        }
    }
    fn subsystem(value: Option<SubsystemDraft>) -> Self {
        let value = value.unwrap_or(SubsystemDraft {
            id: String::new(),
            version: "0.1.0".into(),
            scope: "tenant".into(),
            document_types: vec![],
            components: vec![],
        });
        Self {
            kind: EditorKind::Subsystem,
            focused: 0,
            fields: vec![
                Field {
                    label: "Subsystem ID",
                    value: value.id,
                },
                Field {
                    label: "Version",
                    value: value.version,
                },
                Field {
                    label: "Scope",
                    value: value.scope,
                },
                Field {
                    label: "Document types",
                    value: value.document_types.join(", "),
                },
                Field {
                    label: "Components",
                    value: value.components.join(", "),
                },
            ],
        }
    }
}

fn upsert<T>(values: &mut Vec<T>, value: T, id: impl Fn(&T) -> &str) {
    let key = id(&value).to_owned();
    if let Some(index) = values.iter().position(|current| id(current) == key) {
        values[index] = value;
    } else {
        values.push(value);
    }
}
