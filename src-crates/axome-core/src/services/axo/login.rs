use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use axo_ai::auth::provider::{DeviceCode, LoginInteraction, LoginPrompt, LoginSelect};
use axome_protocol::axo::{
    AxoLoginDeviceCode, AxoLoginOption, AxoLoginQuestion, AxoLoginQuestionKind, AxoLoginStarted,
    AxoLoginStatus, AxoLoginUrl, AxoLoginView, AxoPiMethod, AxoPiSignInMethod, AxoPiSignInOption,
};
use parking_lot::Mutex;
use tokio::{sync::oneshot, task::JoinHandle};

use super::AxoService;
use crate::errors::ApiError;

pub(super) struct Login {
    id: String,
    task: JoinHandle<()>,
    state: Arc<Mutex<LoginState>>,
}

impl Login {
    async fn stop(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A login's current state, shared by its task (through `Interaction`) and the RPCs.
#[derive(Default)]
struct LoginState {
    view: AxoLoginView,
    /// Questions asked so far; the latest one's id.
    questions: u32,
    /// Answers `view.question`.
    answer: Option<oneshot::Sender<String>>,
    outcome: Option<Result<(), String>>,
}

impl LoginState {
    /// Delivers `answer` to the open question `question_id`.
    fn answer(&mut self, question_id: u32, answer: String) -> Result<(), ApiError> {
        let gone =
            || ApiError::InvalidArgument("Login is no longer waiting for this answer".into());
        let question = self
            .view
            .question
            .as_ref()
            .filter(|question| question.id == question_id)
            .ok_or_else(gone)?;
        if let AxoLoginQuestionKind::Select { options } = &question.kind {
            if !options.iter().any(|option| option.id == answer) {
                return Err(ApiError::InvalidArgument("Unknown option".into()));
            }
        }
        self.view.question = None;
        self.answer
            .take()
            .ok_or_else(gone)?
            .send(answer)
            .map_err(|_| gone())
    }
}

/// The UI side of a login: each request overwrites the matching part of the view.
struct Interaction(Arc<Mutex<LoginState>>);

impl Interaction {
    async fn ask(
        &self,
        message: &str,
        kind: AxoLoginQuestionKind,
    ) -> Result<String, axo_ai::Error> {
        let (sender, receiver) = oneshot::channel();
        let id = {
            let mut state = self.0.lock();
            state.questions += 1;
            let id = state.questions;
            state.view.question = Some(AxoLoginQuestion {
                id,
                message: message.to_owned(),
                kind,
            });
            state.answer = Some(sender);
            id
        };
        // The provider drops this future when the answer is no longer needed (its browser
        // callback won); the question must disappear with it.
        let _withdraw = Withdraw { state: &self.0, id };
        receiver
            .await
            .map_err(|_| axo_ai::Error::Auth("Login was cancelled".into()))
    }
}

struct Withdraw<'a> {
    state: &'a Mutex<LoginState>,
    id: u32,
}

impl Drop for Withdraw<'_> {
    fn drop(&mut self) {
        let mut state = self.state.lock();
        if state
            .view
            .question
            .as_ref()
            .is_some_and(|question| question.id == self.id)
        {
            state.view.question = None;
            state.answer = None;
        }
    }
}

#[async_trait]
impl LoginInteraction for Interaction {
    async fn open_url(&self, url: &str, instructions: Option<&str>) {
        self.0.lock().view.url = Some(AxoLoginUrl {
            url: url.to_owned(),
            instructions: instructions.map(str::to_owned),
        });
    }

    async fn device_code(&self, code: &DeviceCode) {
        self.0.lock().view.device_code = Some(AxoLoginDeviceCode {
            user_code: code.user_code.clone(),
            verification_url: code.verification_url.clone(),
            expires_in_seconds: code.expires_in_seconds,
        });
    }

    async fn prompt(&self, prompt: &LoginPrompt) -> Result<String, axo_ai::Error> {
        self.ask(
            &prompt.message,
            AxoLoginQuestionKind::Prompt {
                placeholder: prompt.placeholder.clone(),
                secret: prompt.secret,
            },
        )
        .await
    }

    async fn select(&self, select: &LoginSelect) -> Result<String, axo_ai::Error> {
        self.ask(
            &select.message,
            AxoLoginQuestionKind::Select {
                options: select
                    .options
                    .iter()
                    .map(|option| AxoLoginOption {
                        id: option.id.clone(),
                        label: option.label.clone(),
                    })
                    .collect(),
            },
        )
        .await
    }

    async fn progress(&self, message: &str) {
        self.0.lock().view.progress = Some(message.to_owned());
    }
}

impl AxoService {
    pub(super) async fn login_stop(&self) {
        if let Some(login) = self.login.lock().await.take() {
            login.stop().await;
        }
    }

    pub(crate) async fn login_start(
        &self,
        provider: String,
        folder: Option<&std::path::Path>,
    ) -> Result<AxoLoginStarted, ApiError> {
        let engine = self.engine().await?;
        // With a `folder` the id names a project extension provider; drivers are host accounts.
        let driver = folder
            .is_none()
            .then(|| super::providers::account(&engine.models, engine.axo.drivers(), &provider))
            .flatten();
        if let Some(super::providers::Account::Driver { factory, .. }) = driver {
            self.ensure_open()?;
            let status = factory.auth_status().await.map_err(super::axo_error)?;
            if !status.actions.login {
                return Err(ApiError::InvalidArgument(format!(
                    "{provider} does not support login"
                )));
            }
            let drivers = Arc::clone(engine.axo.drivers());
            let driver_id = provider.clone();
            return self
                .start_login(provider, move |interaction| async move {
                    factory
                        .login(&interaction)
                        .await
                        .map_err(|error| error.to_string())?;
                    if let Err(error) = drivers.refresh_models(&driver_id).await {
                        tracing::debug!(driver = %driver_id, %error, "driver model refresh after login failed");
                    }
                    Ok(())
                })
                .await;
        }
        let models = {
            let mut state = engine.extensions.mutation.lock().await;
            self.ensure_open()?;
            self.provider_models(&engine, &mut state, folder, &provider)
                .await?
        };
        if !super::providers::provider_actions(&models, &provider)
            .await?
            .login
        {
            return Err(ApiError::InvalidArgument(format!(
                "{provider} does not support login"
            )));
        }
        let folder = folder.map(std::path::Path::to_owned);
        self.start_login(provider.clone(), move |interaction| async move {
            let mut login = std::pin::pin!(models.login(&provider, &interaction));
            let result = if let Some(folder) = &folder {
                let first = {
                    let current = engine.extensions.mutation.lock().await;
                    match Self::check_active_project_provider(&current, folder, &provider) {
                        Err(error) => {
                            std::task::Poll::Ready(Err(axo_ai::Error::Auth(error.to_string())))
                        }
                        // axo captures the provider and credential slot on first poll.
                        // Do not keep the gate while the user responds to login prompts.
                        Ok(()) => futures_util::poll!(&mut login),
                    }
                };
                match first {
                    std::task::Poll::Ready(result) => result,
                    std::task::Poll::Pending => login.await,
                }
            } else {
                login.await
            };
            result.map_err(|error| error.to_string())
        })
        .await
    }

    /// What pi can sign in to, on the host's bridge.
    pub(crate) async fn pi_sign_in_options(&self) -> Result<Vec<AxoPiSignInOption>, ApiError> {
        let engine = self.engine().await?;
        let options = Self::pi_options(&engine.pi.instance()?).await?;
        Ok(options
            .into_iter()
            .filter_map(|option| {
                let methods: Vec<_> = option
                    .methods
                    .into_iter()
                    .filter_map(|(method, label)| {
                        let method = match method {
                            axo_pi::Method::Oauth => AxoPiMethod::Oauth,
                            axo_pi::Method::ApiKey => AxoPiMethod::ApiKey,
                            axo_pi::Method::Config | axo_pi::Method::Ambient => return None,
                        };
                        Some(AxoPiSignInMethod { method, label })
                    })
                    .collect();
                (!methods.is_empty()).then_some(AxoPiSignInOption {
                    provider: option.pi_provider,
                    name: option.name,
                    methods,
                })
            })
            .collect())
    }

    /// Signs in to pi's `provider` through the shared login dialog protocol. Host only.
    pub(crate) async fn pi_sign_in_start(
        &self,
        provider: String,
        method: AxoPiMethod,
    ) -> Result<AxoLoginStarted, ApiError> {
        if provider.trim().is_empty() {
            return Err(ApiError::InvalidArgument(
                "pi provider must not be empty".into(),
            ));
        }
        let engine = self.engine().await?;
        self.ensure_open()?;
        // One instance throughout: a mode change stops it, and the sign-in fails rather than
        // landing in the other credential store.
        let pi = engine.pi.instance()?;
        let method = match method {
            AxoPiMethod::Oauth => axo_pi::Method::Oauth,
            AxoPiMethod::ApiKey => axo_pi::Method::ApiKey,
        };
        let supported = Self::pi_options(&pi).await?.iter().any(|option| {
            option.pi_provider == provider
                && option.methods.iter().any(|(offered, _)| *offered == method)
        });
        if !supported {
            return Err(ApiError::InvalidArgument(format!(
                "pi cannot sign in to {provider} with {method:?}"
            )));
        }
        let label = format!("{}{provider}", axo_pi::PREFIX);
        self.start_login(label, move |interaction| async move {
            pi.sign_in(&provider, method, &interaction)
                .await
                .map_err(|error| error.to_string())
        })
        .await
    }

    async fn pi_options(pi: &axo_pi::Pi) -> Result<Vec<axo_pi::SignInOption>, ApiError> {
        pi.sign_in_options()
            .await
            .map_err(|error| ApiError::Internal(format!("pi sign-in options failed: {error}")))
    }

    /// Replaces any login in the slot with `run`, driven by a fresh `Interaction`; on success
    /// the models resync.
    async fn start_login<F, Fut>(&self, label: String, run: F) -> Result<AxoLoginStarted, ApiError>
    where
        F: FnOnce(Interaction) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let mut slot = self.login.lock().await;
        self.ensure_open()?;
        // Wait for cancellation to release the single loopback listener before starting another.
        if let Some(old) = slot.take() {
            old.stop().await;
        }
        let login_id = uuid::Uuid::new_v4().to_string();
        let state = Arc::new(Mutex::new(LoginState::default()));
        let service = self.this.clone();
        let task = tokio::spawn({
            let state = state.clone();
            async move {
                let result = run(Interaction(state.clone())).await;
                match &result {
                    Ok(()) => {
                        if let Some(service) = service.upgrade() {
                            service.sync_models_after_credential_change().await;
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, provider = %label, "Provider login failed")
                    }
                }
                state.lock().outcome = Some(result);
            }
        });
        *slot = Some(Login {
            id: login_id.clone(),
            task,
            state,
        });
        Ok(AxoLoginStarted { login_id })
    }

    pub(crate) async fn login_submit(
        &self,
        login_id: &str,
        question_id: u32,
        answer: String,
    ) -> Result<(), ApiError> {
        let slot = self.login.lock().await;
        let login = slot
            .as_ref()
            .filter(|login| login.id == login_id)
            .ok_or_else(|| ApiError::NotFound(format!("Login {login_id}")))?;
        let result = login.state.lock().answer(question_id, answer);
        result
    }

    pub(crate) async fn login_status(&self, login_id: &str) -> Result<AxoLoginStatus, ApiError> {
        let mut slot = self.login.lock().await;
        let login = slot
            .as_ref()
            .filter(|login| login.id == login_id)
            .ok_or_else(|| ApiError::NotFound(format!("Login {login_id}")))?;
        let status = {
            let state = login.state.lock();
            match &state.outcome {
                Some(Ok(())) => AxoLoginStatus::Done,
                Some(Err(message)) => AxoLoginStatus::Failed {
                    message: message.clone(),
                },
                None => AxoLoginStatus::Pending {
                    view: state.view.clone(),
                },
            }
        };
        if !matches!(status, AxoLoginStatus::Pending { .. }) {
            *slot = None;
        }
        Ok(status)
    }

    pub(crate) async fn login_cancel(&self, login_id: &str) -> Result<(), ApiError> {
        let mut slot = self.login.lock().await;
        if slot.as_ref().is_some_and(|login| login.id == login_id) {
            slot.take().unwrap().stop().await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> LoginPrompt {
        LoginPrompt {
            message: "Paste the code".into(),
            placeholder: None,
            secret: false,
        }
    }

    fn question_id(state: &Mutex<LoginState>) -> Option<u32> {
        state
            .lock()
            .view
            .question
            .as_ref()
            .map(|question| question.id)
    }

    #[tokio::test]
    async fn login_questions_follow_the_provider() {
        let state = Arc::new(Mutex::new(LoginState::default()));
        let interaction = Arc::new(Interaction(state.clone()));

        // An answer reaches the open question.
        let asking = tokio::spawn({
            let interaction = interaction.clone();
            async move { interaction.prompt(&prompt()).await }
        });
        while question_id(&state).is_none() {
            tokio::task::yield_now().await;
        }
        assert_eq!(question_id(&state), Some(1));
        state.lock().answer(1, "code".into()).unwrap();
        assert_eq!(asking.await.unwrap().unwrap(), "code");
        assert_eq!(question_id(&state), None);

        // A prompt the provider drops disappears.
        let asking = tokio::spawn({
            let interaction = interaction.clone();
            async move { interaction.prompt(&prompt()).await }
        });
        while question_id(&state).is_none() {
            tokio::task::yield_now().await;
        }
        asking.abort();
        let _ = asking.await;
        assert_eq!(question_id(&state), None);
        assert!(state.lock().answer.is_none());

        // A stale answer is refused and the open question stays.
        let asking = tokio::spawn({
            let interaction = interaction.clone();
            async move { interaction.prompt(&prompt()).await }
        });
        while question_id(&state).is_none() {
            tokio::task::yield_now().await;
        }
        assert_eq!(question_id(&state), Some(3));
        assert!(state.lock().answer(1, "stale".into()).is_err());
        assert_eq!(question_id(&state), Some(3));
        asking.abort();
    }
}
