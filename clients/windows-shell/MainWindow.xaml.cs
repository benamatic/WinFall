using System.Windows;
using System.Windows.Controls;
using System.Text.Json;

namespace WinFall.WindowsShell;

public partial class MainWindow : Window
{
    private readonly IProcessController _processController;
    private readonly IShellCommandProvider _commandProvider;
    private readonly ShellSettingsStore _settingsStore;
    private readonly ShellHistoryStore _historyStore;
    private readonly ConversationMemoryStore _memoryStore;
    private readonly HashSet<string> _rememberedTaskIds = [];
    private bool _memoryResumeOnNextRequest;
    private readonly BrainRecoveryService _brainRecovery = new();
    private readonly ChatGPTPlanService _chatGPTPlan = new();
    private Task<ChatGPTPlanStatus>? _chatGPTStatusTask;
    private string? _lastOllamaModel;
    private string? _lastChatGPTModel;
    private static readonly string[] ChatGPTModelChoices = ["gpt-6-luna", "gpt-5.6-luna", "gpt-6.1-terra", "default"];
    private readonly AlwaysOnVoiceService _alwaysOnVoice = new();
    private readonly LocalReplySpeech _replySpeech = new();
    private readonly GlobalShortcutManager _shortcutManager = new();
    private readonly List<ShellHistoryEntry> _historyEntries = [];
    private readonly ActivityTimeline _activityTimeline = new();
    private ClickThroughOverlayWindow? _overlayWindow;
    private ConfirmationPromptWindow? _confirmationPrompt;
    private bool _overlaySuppressed;
    private OverlayState _currentOverlayState = OverlayState.Idle;
    private readonly System.Collections.ObjectModel.ObservableCollection<SessionTaskItem> _sessionTasks = [];
    private sealed record SessionTaskItem(string Id, string State, string Title)
    {
        public string Display => $"{State}: {Title}";
    }
    private DateTimeOffset? _runStartedAt;
    private ShellMode? _runMode;
    private string? _runTaskPreview;
    private bool _allowApplicationClose;
    private bool _voiceStopping;
    private string _microphoneDeviceId = "default";
    private bool _refreshingMicrophones;
    private bool _refreshingModels;
    private bool _refreshingShortcut;
    private bool _holdMode;
    private bool _holdReady;
    private bool _holdAcceptInput;
    private bool? _holdStreaming;
    private bool _exiting;
    private string? _pendingVoiceText;
    private readonly System.Windows.Threading.DispatcherTimer _voiceRunTimer = new()
    {
        // Brief grace for a new speech onset after a final local transcript.
        // Native streaming input bypasses this fallback timer.
        Interval = TimeSpan.FromMilliseconds(250)
    };
    private const int DiagnosticCharacterLimit = 64 * 1024;
    private int _diagnosticCharacters;
    private bool _diagnosticScrollScheduled;
    private Task? _stopTask;
    private ProcessLaunchRequest? _sessionRequest;
    private bool _sessionReady;
    private bool _closingSession;
    private (string Text, bool Spoken)? _pendingTask;
    private TaskCompletionSource? _stopAcknowledged;
    private CancellationTokenSource? _reconnectCancellation;
    private int _reconnectAttempt;
    private bool _localAudioApproved;
    private bool _audioStreaming;
    private bool _audioTranscribing;
    private bool _audioInputPending;
    private bool _audioTask;
    private bool _audioPipelineFailed;
    private readonly PendingVoiceUtterance _pendingVoiceAudio = new();
    private enum VoiceInputRoute { None, Live, Buffered }
    private VoiceInputRoute _voiceInputRoute;
    private CancellationTokenSource _audioWriteScope = new();
    private Task _audioStartWrite = Task.CompletedTask;
    private bool _steeringTransition;
    private DateTimeOffset _audioRequestStartedAt;
    private string? _activeTaskId;
    private bool _suppressReplyAudio;
    private bool _discardPlaybackUtterance;
    private long _replyPlaybackGeneration;

    public MainWindow(
        IProcessController processController,
        IShellCommandProvider commandProvider,
        ShellSettingsStore? settingsStore = null,
        ShellHistoryStore? historyStore = null,
        ConversationMemoryStore? memoryStore = null, bool suppressOverlay = false)
    {
        _overlaySuppressed = suppressOverlay;
        InitializeComponent();
        _processController = processController;
        _commandProvider = commandProvider;
        _settingsStore = settingsStore ?? new ShellSettingsStore();
        _historyStore = historyStore ?? new ShellHistoryStore();
        _memoryStore = memoryStore ?? new ConversationMemoryStore();
        SessionTasksListBox.ItemsSource = _sessionTasks;
        ActivityListBox.ItemsSource = _activityTimeline.Steps;
        _processController.OutputReceived += OnProcessOutputReceived;
        _processController.ProcessExited += OnProcessExited;
        _shortcutManager.Activated += OnGlobalShortcutActivated;
        _shortcutManager.HoldReleased += OnHoldReleased;
        _shortcutManager.Registered += OnGlobalShortcutRegistered;
        _shortcutManager.RegistrationFailed += OnGlobalShortcutRegistrationFailed;
        _alwaysOnVoice.TranscriptReceived += OnVoiceTranscriptReceived;
        _alwaysOnVoice.PartialReceived += OnVoicePartialReceived;
        _alwaysOnVoice.AudioStarted += OnAudioStarted;
        _alwaysOnVoice.AudioChunkReceived += OnAudioChunkReceived;
        _alwaysOnVoice.AudioEnded += OnAudioEnded;
        _alwaysOnVoice.StatusChanged += OnVoiceStatusChanged;
        _alwaysOnVoice.ErrorReceived += OnVoiceErrorReceived;
        _replySpeech.Completed += OnReplySpeechCompleted;
        _voiceRunTimer.Tick += OnVoiceRunTimer;
        _shortcutManager.Attach(this);

        var settingsResult = _settingsStore.Load();
        _microphoneDeviceId = settingsResult.Settings.MicrophoneDeviceId ?? "default";
        _lastOllamaModel = settingsResult.Settings.LastOllamaModel;
        _lastChatGPTModel = settingsResult.Settings.LastChatGPTModel;
        ShortcutComboBox.ItemsSource = GlobalShortcutManager.Shortcuts;
        ShortcutActionComboBox.ItemsSource = GlobalShortcutManager.Actions;
        ShortcutComboBox.SelectedItem = GlobalShortcutManager.NormalizeShortcut(settingsResult.Settings.Shortcut);
        ShortcutActionComboBox.SelectedItem = GlobalShortcutManager.NormalizeAction(settingsResult.Settings.ShortcutAction);
        _holdMode = ShortcutActionComboBox.SelectedItem as string == GlobalShortcutManager.HoldAction;
        _shortcutManager.SetHoldMode(_holdMode);
        _shortcutManager.Configure(ShortcutComboBox.SelectedItem as string);
        ShortcutComboBox.SelectionChanged += OnShortcutPreferenceChanged;
        ShortcutActionComboBox.SelectionChanged += OnShortcutPreferenceChanged;
        SpeakRepliesCheckBox.IsChecked = settingsResult.Settings.SpeakReplies;
        SpeakRepliesCheckBox.Checked += OnSpeakRepliesChanged;
        SpeakRepliesCheckBox.Unchecked += OnSpeakRepliesChanged;
        MemoryEnabledCheckBox.IsChecked = settingsResult.Settings.MemoryEnabled;
        MemoryEnabledCheckBox.Checked += OnMemoryPreferenceChanged;
        MemoryEnabledCheckBox.Unchecked += OnMemoryPreferenceChanged;
        CustomInstructionsTextBox.Text = _memoryStore.CustomInstructions;
        RenderMemory();
        BrainEndpointTextBox.Text = settingsResult.Settings.BrainEndpoint;
        SecondsTextBox.Text = settingsResult.Settings.Seconds.ToString();
        ActionSpeedComboBox.SelectedIndex =
            settingsResult.Settings.ActionRatePerMinute == ShellSettingsDefaults.FastActionRate ? 1 : 0;
        ModelTextBox.Text = settingsResult.Settings.Model;
        SelectProvider(settingsResult.Settings.Provider);
        if (settingsResult.Settings.Provider == "local" && settingsResult.Settings.Model == "local-default")
        {
            var provider = Environment.GetEnvironmentVariable("FREEFALL_PROVIDER", EnvironmentVariableTarget.User)
                ?? Environment.GetEnvironmentVariable("FREEFALL_PROVIDER");
            if (provider?.StartsWith("ollama:", StringComparison.OrdinalIgnoreCase) == true
                && ShellSafetyBoundary.IsSafeSettingValue(provider[7..]))
            {
                SelectProvider("ollama");
                ModelTextBox.Text = provider[7..];
            }
        }
        if (SelectedProvider() == "ollama")
            _lastOllamaModel = ModelTextBox.Text;
        if (SelectedProvider() == "chatgpt")
        {
            var savedModel = ShellSafetyBoundary.IsSafeSettingValue(ModelTextBox.Text)
                ? ModelTextBox.Text : "gpt-6-luna";
            ModelTextBox.ItemsSource = ChatGPTModelChoices;
            ModelTextBox.Text = savedModel;
            _lastChatGPTModel = savedModel;
        }
        UpdateProviderDisclosure();
        SettingsStatusTextBlock.Text = settingsResult.LoadedFromDisk
            ? "Loaded from per-user app data."
            : "Using safe defaults.";

        _historyEntries.AddRange(_historyStore.Load(out var historyDiagnostic));
        RenderHistory();
        StopButton.IsEnabled = false;
        MicrophoneComboBox.Items.Add(new MicrophoneDevice("default", "System default"));
        if (_microphoneDeviceId != "default")
            MicrophoneComboBox.Items.Add(new MicrophoneDevice(_microphoneDeviceId, "Checking saved microphone…"));
        MicrophoneComboBox.SelectedItem = MicrophoneComboBox.Items.Cast<MicrophoneDevice>()
            .First(device => device.Id == _microphoneDeviceId);
        MicrophoneComboBox.SelectionChanged += OnMicrophoneSelectionChanged;
        AppendDiagnostic("Presentation shell ready. Dry-run is selected by default.");
        if (settingsResult.Diagnostic is not null)
        {
            AppendDiagnostic("Settings recovery: " + settingsResult.Diagnostic);
        }

        if (historyDiagnostic is not null)
        {
            AppendDiagnostic("History recovery: " + historyDiagnostic);
        }

        OnboardingTextBlock.Text = settingsResult.LoadedFromDisk
            ? "Review the current disclosure before connecting."
            : "Choose a mode, review the disclosure, then Run.";
        ModelTextBox.AddHandler(System.Windows.Controls.TextBox.TextChangedEvent,
            new TextChangedEventHandler(OnModelTextChanged));
        ModeComboBox.SelectionChanged += OnSessionSettingChanged;
        PrivateAppTextBox.TextChanged += OnSessionSettingChanged;
        BrainEndpointTextBox.TextChanged += OnSessionSettingChanged;
        SecondsTextBox.TextChanged += OnSessionSettingChanged;
        ActionSpeedComboBox.SelectionChanged += OnActionSpeedChanged;
        DisclosureAcceptedCheckBox.Checked += OnDisclosureGranted;
        DisclosureAcceptedCheckBox.Unchecked += OnDisclosureRevoked;
        Loaded += OnShellLoaded;
    }

    public async Task StopForApplicationExitAsync()
    {
        _exiting = true;
        CancelRecovery();
        _voiceRunTimer.Stop();
        await CancelHoldAsync();
        await _alwaysOnVoice.StopAsync();
        await CloseSessionAsync();
        _replySpeech.Dispose();
        _overlayWindow?.Close();
        _shortcutManager.Dispose();
        await _processController.DisposeAsync();
    }

    public void AllowApplicationClose() => _allowApplicationClose = true;

    private async void OnTalkClicked(object sender, RoutedEventArgs e) => await ToggleMicrophoneAsync();

    public bool IsListening => _alwaysOnVoice.IsRunning;
    public bool CanToggleMicrophone => !_voiceStopping && !_exiting && TalkButton.IsEnabled;
    public bool CanStopTask => !_exiting && (_sessionReady || _processController.IsRunning || _holdAcceptInput);
    public bool SpeakRepliesEnabled => SpeakRepliesCheckBox.IsChecked.GetValueOrDefault();
    public void ToggleSpokenReplies() => SpeakRepliesCheckBox.IsChecked = !SpeakRepliesEnabled;
    public void StopSpeaking() => InterruptReplySpeech();

    public async Task StopFromTrayAsync()
    {
        if (CanStopTask)
        {
            CancelRecovery();
            _voiceRunTimer.Stop();
            await StopProcessAsync();
        }
    }

    public async Task ToggleMicrophoneAsync()
    {
        if (!CanToggleMicrophone) return;
        if (_alwaysOnVoice.IsRunning)
        {
            _voiceStopping = true;
            ClearPendingVoiceAudio();
            ClearVoiceDraft();
            _voiceRunTimer.Stop();
            TalkButton.IsEnabled = false;
            try
            {
                await CancelHoldAsync();
                if (_audioStreaming || _audioTranscribing)
                    await StopProcessAsync();
                await _alwaysOnVoice.StopAsync();
                TalkButton.Content = "Listen";
                TalkStatusTextBlock.Text = "Microphone muted. Press Listen to resume local voice control.";
            }
            catch (Exception ex)
            {
                AppendDiagnostic("Local voice stop: " + ex.Message);
                TalkStatusTextBlock.Text = "Voice listener needs attention; retry Mute.";
            }
            finally
            {
                _voiceStopping = false;
                TalkButton.IsEnabled = true;
            }
            return;
        }

        await StartAlwaysOnVoiceAsync();
    }

    private async void OnShellLoaded(object sender, RoutedEventArgs e)
    {
        Loaded -= OnShellLoaded;
        _ = RefreshOllamaModelsAsync();
        if (SelectedProvider() == "chatgpt")
            _ = RefreshChatGPTPlanAsync();
        await RefreshMicrophonesAsync();
        await StartAlwaysOnVoiceAsync();
    }

    private async Task StartAlwaysOnVoiceAsync()
    {
        if (_alwaysOnVoice.IsRunning)
        {
            return;
        }

        TalkButton.IsEnabled = false;
        TalkStatusTextBlock.Text = "Starting local voice listener…";
        try
        {
            _holdReady = false;
            _holdAcceptInput = false;
            _holdStreaming = null;
            _discardPlaybackUtterance = false;
            await _alwaysOnVoice.StartAsync(_microphoneDeviceId, _holdMode);
            await UpdateVoiceStreamingAsync();
            TalkButton.Content = "Mute";
        }
        catch (Exception ex)
        {
            TalkButton.Content = "Listen";
            TalkStatusTextBlock.Text = "Voice listener unavailable; press Listen to retry.";
            AppendDiagnostic($"Local voice recovery: {ex.Message}");
            SetOverlayState(OverlayState.Error);
        }
        finally
        {
            TalkButton.IsEnabled = true;
        }
    }

    private bool CanStreamAudio => _sessionReady && _localAudioApproved && !_audioPipelineFailed
        && !_closingSession && !_voiceStopping && !_exiting && _stopTask is null
        && !_suppressReplyAudio
        && (SelectedMode() != ShellMode.Drive || DriveConsentAccepted())
        && (SelectedMode() != ShellMode.Background || !string.IsNullOrWhiteSpace(PrivateAppTextBox.Text)
            || BackgroundScreenConsentCheckBox.IsChecked.GetValueOrDefault())
        && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault();

    private bool CanSteerTask => _sessionReady && _runStartedAt.HasValue
        && SelectedProvider() == "chatgpt" && !_closingSession && _stopTask is null
        && !_audioStreaming && !_audioTranscribing && !_audioInputPending
        && !_steeringTransition
        && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault();

    private async Task SpeakReplyAsync(string text)
    {
        if (!SpeakRepliesCheckBox.IsChecked.GetValueOrDefault() || _audioStreaming || _holdAcceptInput
            || _voiceInputRoute != VoiceInputRoute.None || _pendingVoiceAudio.HasPending) return;
        // Stop an earlier reply before assigning the new playback generation.
        InterruptReplySpeech();
        _suppressReplyAudio = true;
        var generation = ++_replyPlaybackGeneration;
        await UpdateVoiceStreamingAsync();
        if (generation != _replyPlaybackGeneration || !_suppressReplyAudio || _exiting || _closingSession) return;
        try
        {
            _replySpeech.Speak(text);
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Windows spoken reply unavailable: " + ex.GetType().Name);
            _suppressReplyAudio = false;
            await UpdateVoiceStreamingAsync();
        }
    }

    private void OnSpeakRepliesChanged(object sender, RoutedEventArgs e)
    {
        var enabled = SpeakRepliesCheckBox.IsChecked.GetValueOrDefault();
        if (!enabled) InterruptReplySpeech();
        if (IsLoaded && !_settingsStore.TrySaveSpeechPreference(enabled, out var diagnostic))
            AppendDiagnostic("Speech preference: " + diagnostic);
    }

    private void RenderMemory()
    {
        MemoryTextBox.Text = _memoryStore.Context();
        MemoryStatusTextBlock.Text = MemoryEnabledCheckBox.IsChecked.GetValueOrDefault()
            ? "Memory is on. Saved standing preferences and recent user requests are available to the selected model."
            : "Memory is off. Saved preferences and recent requests stay local until enabled.";
    }

    private async void OnMemoryPreferenceChanged(object sender, RoutedEventArgs e)
    {
        var enabled = MemoryEnabledCheckBox.IsChecked.GetValueOrDefault();
        _memoryResumeOnNextRequest = false;
        if (IsLoaded && !_settingsStore.TrySaveMemoryPreference(enabled, out var diagnostic))
            AppendDiagnostic("Memory preference: " + diagnostic);
        RenderMemory();
        await SendMemoryAsync(enabled ? _memoryStore.SessionContext() : "");
    }

    private async void OnSaveCustomInstructionsClicked(object sender, RoutedEventArgs e)
    {
        if (!_memoryStore.TrySetCustomInstructions(CustomInstructionsTextBox.Text, out var diagnostic))
        {
            CustomInstructionsStatusTextBlock.Text = diagnostic;
            return;
        }
        CustomInstructionsTextBox.Text = _memoryStore.CustomInstructions;
        CustomInstructionsStatusTextBlock.Text = "Standing preferences saved locally.";
        RenderMemory();
        if (MemoryEnabledCheckBox.IsChecked.GetValueOrDefault() && !_memoryResumeOnNextRequest)
            await SendMemoryAsync(_memoryStore.SessionContext());
    }

    private async void OnClearRememberedClicked(object sender, RoutedEventArgs e)
    {
        if (!_memoryStore.TryClearRemembered(out var diagnostic))
        {
            CustomInstructionsStatusTextBlock.Text = diagnostic;
            return;
        }
        CustomInstructionsStatusTextBlock.Text = "Remembered tasks cleared; standing preferences retained.";
        await ResetSessionMemoryAsync();
    }

    private async void OnClearMemoryClicked(object sender, RoutedEventArgs e)
    {
        if (!_memoryStore.TryClear(out var diagnostic))
        {
            CustomInstructionsStatusTextBlock.Text = diagnostic;
            AppendDiagnostic(diagnostic);
            return;
        }
        CustomInstructionsTextBox.Text = _memoryStore.CustomInstructions;
        CustomInstructionsStatusTextBlock.Text = "All local memory cleared.";
        await ResetSessionMemoryAsync();
    }

    private async Task ResetSessionMemoryAsync()
    {
        RenderMemory();
        _memoryResumeOnNextRequest = MemoryEnabledCheckBox.IsChecked.GetValueOrDefault()
            && (_runStartedAt.HasValue || _audioInputPending);
        await SendMemoryAsync("");
        if (MemoryEnabledCheckBox.IsChecked.GetValueOrDefault() && !_memoryResumeOnNextRequest)
            await SendMemoryAsync(_memoryStore.SessionContext());
    }
    private async Task EnableMemoryForRequestAsync()
    {
        if (!_memoryResumeOnNextRequest) return;
        _memoryResumeOnNextRequest = false;
        if (MemoryEnabledCheckBox.IsChecked.GetValueOrDefault())
            await SendMemoryAsync(_memoryStore.SessionContext());
    }

    private async Task SendMemoryAsync(string text)
    {
        if (!_sessionReady || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault()) return;
        try
        {
            await _processController.SendMemoryAsync(text);
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Memory update could not reach the local session: " + ex.GetType().Name);
        }
    }

    private async Task HandleSessionReadyAsync()
    {
        if (_closingSession || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault()) return;
        var recovered = _reconnectAttempt > 0;
        CancelRecovery();
        var generation = _processController.SessionGeneration;
        _rememberedTaskIds.Clear();
        _sessionTasks.Clear();
        UpdateTaskActionButtons();
        _memoryResumeOnNextRequest = false;
        _sessionReady = true;
        ConnectionStatusText.Text = "Connected · ready";
        if (recovered)
        {
            RecoveryTextBlock.Text = "Connection restored. Send a new request to continue.";
            AppendDiagnostic("Persistent session reconnected; interrupted requests were not replayed.");
            SetOverlayState(_alwaysOnVoice.IsRunning ? OverlayState.Listening : OverlayState.Idle);
        }
        await SendMemoryAsync(MemoryEnabledCheckBox.IsChecked.GetValueOrDefault()
            ? _memoryStore.SessionContext() : "");
        if (generation != _processController.SessionGeneration || !_sessionReady) return;
        await UpdateVoiceStreamingAsync();
        await SendPendingTaskAsync();
    }

    private void InterruptReplySpeech()
    {
        _replyPlaybackGeneration++;
        if (_replySpeech.IsSpeaking)
            _replySpeech.Stop();
        else if (_suppressReplyAudio)
            _ = ReleaseReplySuppressionAsync(_replyPlaybackGeneration);
    }

    private void OnReplySpeechCompleted(object? sender, EventArgs e) =>
        _ = ReleaseReplySuppressionAsync(_replyPlaybackGeneration);

    private async Task ReleaseReplySuppressionAsync(long generation)
    {
        await Task.Delay(300);
        if (generation != _replyPlaybackGeneration || _replySpeech.IsSpeaking) return;
        _suppressReplyAudio = false;
        await UpdateVoiceStreamingAsync();
    }

    private async Task UpdateVoiceStreamingAsync()
    {
        try
        {
            if (!CanStreamAudio && _voiceInputRoute == VoiceInputRoute.Buffered)
            {
                _pendingVoiceAudio.CancelRecording();
                _voiceInputRoute = VoiceInputRoute.None;
            }
            var streaming = CanStreamAudio;
            if (_holdMode && _holdAcceptInput && _holdStreaming is bool previous && previous != streaming)
                await CancelHoldAsync();
            _holdStreaming = streaming;
            await _alwaysOnVoice.SetStreamingAsync(streaming);
            await PromotePendingVoiceAsync();
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Voice streaming control: " + ex.Message);
        }
    }

    private void ClearPendingVoiceAudio()
    {
        _pendingVoiceAudio.Clear();
        _voiceInputRoute = VoiceInputRoute.None;
        _audioWriteScope.Cancel();
        _audioWriteScope.Dispose();
        _audioWriteScope = new();
        _audioStartWrite = Task.CompletedTask;
    }

    private bool CanBeginVoiceAudio => CanStreamAudio && !_audioStreaming
        && !_audioTranscribing && !_steeringTransition;

    private void OnAudioStarted(object? sender, EventArgs e) => Dispatcher.BeginInvoke(async () =>
    {
        _voiceInputRoute = VoiceInputRoute.None;
        if (!CanStreamAudio || (_holdMode && !_holdAcceptInput)) return;
        if (!CanBeginVoiceAudio || _pendingVoiceAudio.HasPending)
        {
            if (_pendingVoiceAudio.TryBegin(_processController.SessionGeneration))
            {
                _voiceInputRoute = VoiceInputRoute.Buffered;
                TalkStatusTextBlock.Text = "Listening to your next request while processing the previous one.";
            }
            else
                TalkStatusTextBlock.Text = "One voice request is already queued. Please repeat after it starts.";
            return;
        }
        _voiceInputRoute = VoiceInputRoute.Live;
        await BeginVoiceAudioAsync();
    });

    private async Task BeginVoiceAudioAsync()
    {
        _audioStreaming = true;
        _audioInputPending = true;
        _audioRequestStartedAt = DateTimeOffset.UtcNow;
        var newRequest = !_runStartedAt.HasValue;
        if (newRequest)
        {
            _audioTask = true;
            _runStartedAt = _audioRequestStartedAt;
            _runMode = SelectedMode();
            _runTaskPreview = "(voice request)";
        }
        RunButton.IsEnabled = false;
        StopButton.IsEnabled = true;
        TalkStatusTextBlock.Text = "Hearing you; preparing current desktop context.";
        SetOverlayState(OverlayState.Listening);
        var token = _audioWriteScope.Token;
        _audioStartWrite = WriteAudioStartAsync(token);
        try { await _audioStartWrite; }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex) { await OnAudioTransportFailedAsync(ex); }
    }

    private async Task WriteAudioStartAsync(CancellationToken token)
    {
        await EnableMemoryForRequestAsync();
        token.ThrowIfCancellationRequested();
        await _processController.SendAudioStartAsync(token);
    }

    private void OnAudioChunkReceived(object? sender, string pcm) => Dispatcher.BeginInvoke(async () =>
    {
        if (_voiceInputRoute == VoiceInputRoute.Buffered)
        {
            if (!_pendingVoiceAudio.Append(pcm))
            {
                _voiceInputRoute = VoiceInputRoute.None;
                TalkStatusTextBlock.Text = "Queued voice request exceeded the limit; please repeat it.";
            }
            return;
        }
        if (_voiceInputRoute != VoiceInputRoute.Live || !_audioStreaming || !CanStreamAudio) return;
        await WriteVoiceChunkAsync(pcm);
    });

    private async Task WriteVoiceChunkAsync(string pcm)
    {
        var token = _audioWriteScope.Token;
        try
        {
            _audioStartWrite = WriteChunkAfterAsync(_audioStartWrite, pcm, token);
            await _audioStartWrite;
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex) { await OnAudioTransportFailedAsync(ex); }
    }

    private async Task WriteChunkAfterAsync(Task previous, string pcm, CancellationToken token)
    {
        await previous.ConfigureAwait(false);
        token.ThrowIfCancellationRequested();
        await _processController.SendAudioChunkAsync(pcm, token).ConfigureAwait(false);
    }

    private void OnAudioEnded(object? sender, EventArgs e) => Dispatcher.BeginInvoke(async () =>
    {
        if (_holdMode && !_holdAcceptInput) return;
        var route = _voiceInputRoute;
        _voiceInputRoute = VoiceInputRoute.None;
        if (route == VoiceInputRoute.Buffered)
        {
            _pendingVoiceAudio.Complete();
            TalkStatusTextBlock.Text = "Next voice request queued.";
            await PromotePendingVoiceAsync();
        }
        else if (route == VoiceInputRoute.Live && _audioStreaming && CanStreamAudio)
            await EndVoiceAudioAsync();
    });

    private async Task EndVoiceAudioAsync()
    {
        _audioStreaming = false;
        _audioTranscribing = true;
        var token = _audioWriteScope.Token;
        try
        {
            await _audioStartWrite;
            token.ThrowIfCancellationRequested();
            await _processController.SendAudioEndAsync(token);
            TalkStatusTextBlock.Text = "The local brain is transcribing your request.";
            SetOverlayState(OverlayState.Thinking);
            await UpdateVoiceStreamingAsync();
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested) { }
        catch (Exception ex) { await OnAudioTransportFailedAsync(ex); }
    }

    private async Task PromotePendingVoiceAsync()
    {
        if (!CanBeginVoiceAudio) return;
        var chunks = _pendingVoiceAudio.Take(_processController.SessionGeneration);
        if (chunks is null) return;
        var token = _audioWriteScope.Token;
        await BeginVoiceAudioAsync();
        foreach (var chunk in chunks)
        {
            if (token.IsCancellationRequested || !CanStreamAudio || !_audioStreaming) return;
            await WriteVoiceChunkAsync(chunk);
        }
        if (!token.IsCancellationRequested && _audioStreaming && CanStreamAudio)
            await EndVoiceAudioAsync();
    }

    private async Task OnAudioTransportFailedAsync(Exception error)
    {
        if (_audioPipelineFailed) return;
        _audioPipelineFailed = true;
        ClearPendingVoiceAudio();
        _audioStreaming = false;
        _audioTranscribing = false;
        _audioInputPending = false;
        AppendDiagnostic("Local audio stream unavailable; future speech uses local transcription. " + error.GetType().Name);
        await UpdateVoiceStreamingAsync();
        if (_runStartedAt.HasValue)
            await StopProcessAsync();
    }

    private void OnVoiceTranscriptReceived(object? sender, string transcript)
    {
        Dispatcher.BeginInvoke(() =>
        {
            if (_voiceStopping || _exiting || !_alwaysOnVoice.IsRunning || (_holdMode && !_holdAcceptInput))
            {
                return;
            }
            ClearVoiceDraft();
            if (_suppressReplyAudio || _discardPlaybackUtterance)
            {
                // Keep playback-contaminated speech quarantined until the next onset.
                return;
            }
            if (_pendingVoiceText is not null && _pendingVoiceText == TaskTextBox.Text)
            {
                TalkStatusTextBlock.Text = "A voice transcript is already awaiting submission. Please Run it or edit the task.";
                return;
            }
            _pendingVoiceText = transcript;
            TaskTextBox.Text = transcript;
            TaskTextBox.CaretIndex = TaskTextBox.Text.Length;
            TalkStatusTextBlock.Text = "Heard you locally; preparing the task.";
            AppendDiagnostic("Local voice transcript received; no microphone audio was sent to the brain.");
            SetOverlayState(OverlayState.Thinking);

            if (_runStartedAt.HasValue || _audioInputPending || _stopTask is not null || _closingSession)
            {
                TalkStatusTextBlock.Text = CanSteerTask
                    ? "Heard you. Press Steer to send this correction."
                    : "Heard you. Finish or stop the current run, then Run the new task.";
            }
            else if (DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
            {
                _voiceRunTimer.Stop();
                _voiceRunTimer.Start();
            }
            else
            {
                TalkStatusTextBlock.Text = "Heard you. Check the disclosure once to let voice requests run.";
            }
        });
    }

    private void OnVoicePartialReceived(object? sender, VoicePartialEvent partial) => Dispatcher.BeginInvoke(() =>
    {
        if (!_voiceStopping && !_exiting && !_suppressReplyAudio && !_discardPlaybackUtterance
            && _alwaysOnVoice.IsRunning && (!_holdMode || _holdAcceptInput))
            ShowVoiceDraft(partial.Text, partial.Stable);
    });

    private void ShowVoiceDraft(string text, string stable)
    {
        // Provisional speech is never written into the runnable task box.
        var visible = text.Length <= 240 ? text : text[..240] + "…";
        VoiceDraftTextBlock.Text = string.IsNullOrWhiteSpace(stable)
            ? $"Hearing: {visible}" : $"Hearing (stable prefix detected): {visible}";
        VoiceDraftTextBlock.Visibility = Visibility.Visible;
    }

    private void ClearVoiceDraft()
    {
        VoiceDraftTextBlock.Text = "";
        VoiceDraftTextBlock.Visibility = Visibility.Collapsed;
    }

    private void OnVoiceRunTimer(object? sender, EventArgs e)
    {
        _voiceRunTimer.Stop();
        if (!_voiceStopping && !_exiting && _alwaysOnVoice.IsRunning
            && !_runStartedAt.HasValue && !_audioInputPending && _stopTask is null && !_closingSession
            && _pendingVoiceText == TaskTextBox.Text
            && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
        {
            OnRunClicked(this, new RoutedEventArgs());
        }
    }

    private void OnVoiceStatusChanged(object? sender, string status)
    {
        Dispatcher.BeginInvoke(() =>
        {
            if (status == "Hold ready")
            {
                if (!_holdMode || _voiceStopping || _exiting || !_alwaysOnVoice.IsRunning) return;
                _holdReady = true;
                _holdAcceptInput = false;
                _shortcutManager.CancelHold();
                ClearVoiceDraft();
                TalkStatusTextBlock.Text = _shortcutManager.IsRegistered
                    ? $"Hold {_shortcutManager.Shortcut} to talk; release to submit."
                    : "Hold-to-talk shortcut unavailable. Choose an available shortcut in Settings.";
                TalkButton.Content = "Mute";
                if (!_runStartedAt.HasValue && !_sessionReady)
                    StopButton.IsEnabled = false;
                return;
            }
            if (status.StartsWith("Speech detected", StringComparison.Ordinal))
            {
                ClearVoiceDraft();
                _voiceRunTimer.Stop();
                _discardPlaybackUtterance = _suppressReplyAudio;
                if (_replySpeech.IsSpeaking)
                    InterruptReplySpeech();
            }
            if (status == "Stopped")
            {
                _holdReady = false;
                _holdAcceptInput = false;
                _shortcutManager.CancelHold();
            }
            if (status == "Stopped" || status.Contains("no words were recognized", StringComparison.Ordinal)
                || status.Contains("no speech detected", StringComparison.Ordinal))
                ClearVoiceDraft();
            TalkStatusTextBlock.Text = status switch
            {
                "Listening" => $"Listening on {(MicrophoneComboBox.SelectedItem as MicrophoneDevice)?.Name ?? "the selected microphone"}; speech stays local.",
                "Starting" => "Starting local voice listener…",
                "Stopped" => "Microphone muted. Press Listen to resume.",
                _ => status
            };
            if (status == "Listening" && !_voiceStopping && !_exiting)
            {
                TalkButton.Content = "Mute";
                SetOverlayState(OverlayState.Listening);
            }
        });
    }

    private void OnVoiceErrorReceived(object? sender, string error)
    {
        Dispatcher.BeginInvoke(() =>
        {
            TalkButton.Content = _alwaysOnVoice.IsRunning ? "Mute" : "Listen";
            TalkStatusTextBlock.Text = _alwaysOnVoice.IsRunning
                ? "Voice listener reported a problem; review diagnostics."
                : "Voice listener stopped; press Listen to retry.";
            AppendDiagnostic("Local voice listener: " + error);
            SetOverlayState(OverlayState.Error);
            _voiceRunTimer.Stop();
            _pendingVoiceText = null;
            ClearVoiceDraft();
            ClearPendingVoiceAudio();
            if (_audioStreaming || _audioTranscribing || _audioInputPending)
                _ = StopProcessAsync();
            else if (_holdMode)
                _ = CancelHoldAsync();
        });
    }

    private async void OnRunClicked(object sender, RoutedEventArgs e)
    {
        _voiceRunTimer.Stop();
        if (CanSteerTask)
        {
            var correction = TaskTextBox.Text.Trim();
            if (correction.Length == 0) return;
            try
            {
                RunButton.IsEnabled = false;
                await EnableMemoryForRequestAsync();
                await _processController.SendTextAsync(correction, _pendingVoiceText == correction);
                _pendingVoiceText = null;
                SetOverlayState(OverlayState.Thinking, "Steering the active task.");
            }
            catch (Exception ex)
            {
                RunButton.IsEnabled = CanSteerTask;
                AppendDiagnostic("Steering request unavailable: " + ex.GetType().Name);
            }
            return;
        }
        if (_runStartedAt.HasValue || _audioInputPending || _stopTask is not null || _closingSession)
        {
            AppendDiagnostic("A task is active; finish it or press Stop before submitting a new request.");
            return;
        }

        if (!DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
        {
            AppendDiagnostic("Privacy disclosure acknowledgement is required; no client process was started.");
            RecoveryTextBlock.Text = "Recovery: read the disclosure, acknowledge it, then retry. No media was sent.";
            ConnectionStatusText.Text = "Disclosure required";
            SetOverlayState(OverlayState.Paused);
            return;
        }
        CancelRecovery();
        if (!_processController.IsRunning && SelectedProvider() == "chatgpt"
            && !await EnsureChatGPTPlanAsync())
            return;
        if (!DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault() || _runStartedAt.HasValue)
            return;

        if (!TryReadSettings(out var settings))
        {
            AppendDiagnostic("Settings diagnostic: maximum seconds must be a whole number.");
            ConnectionStatusText.Text = "Settings need attention";
            SetOverlayState(OverlayState.Error);
            return;
        }

        if (_settingsStore.TrySave(settings, out var settingsDiagnostic))
        {
            SettingsStatusTextBlock.Text = "Saved non-secret settings.";
        }
        else
        {
            AppendDiagnostic("Settings recovery: " + settingsDiagnostic);
            SettingsStatusTextBlock.Text = "Not persisted; session continues.";
        }

        settings = settings with
        {
            PrivateApp = SelectedPrivateApp(),
            Provider = SelectedProvider(),
            Model = ModelTextBox.Text.Trim(),
            MicrophoneDeviceId = (MicrophoneComboBox.SelectedItem as MicrophoneDevice)?.Id
        };
        var mode = SelectedMode();
        var requestedAt = DateTimeOffset.UtcNow;
        var input = new ShellInputSnapshot(
            TaskTextBox.Text,
            mode,
            requestedAt,
            settings.BrainEndpoint,
            settings.Seconds,
            settings.PrivateApp,
            DisclosureAcknowledged: true,
            Provider: settings.Provider,
            Model: settings.Model,
            MicrophoneDeviceId: settings.MicrophoneDeviceId,
            DriveConsentAcknowledged: !DesktopDriveSelected() && DriveConsentCheckBox.IsChecked.GetValueOrDefault(),
            BackgroundScreenConsentAcknowledged: BackgroundScreenConsentCheckBox.IsChecked.GetValueOrDefault(),
            DesktopDriveConsentAcknowledged: DesktopDriveSelected() && DesktopDriveConsentCheckBox.IsChecked.GetValueOrDefault(),
            ActionRatePerMinute: settings.ActionRatePerMinute);

        if (!_commandProvider.TryCreateLaunchRequest(input, out var request, out var diagnostic)
            || request is null)
        {
            AppendDiagnostic(diagnostic);
            RecoveryTextBlock.Text = "Recovery: no client was started; review the command-provider diagnostic.";
            ConnectionStatusText.Text = "Command not prepared";
            SetOverlayState(OverlayState.Error);
            return;
        }

        try
        {
            if (_processController.IsRunning && (_sessionRequest is null || !_sessionRequest.MatchesSession(request)))
            {
                DisclosureAcceptedCheckBox.IsChecked = false;
                await CloseSessionAsync();
                AppendDiagnostic("Session settings or target identity changed; acknowledge the disclosure again to reconnect.");
                return;
            }
            if (!DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
                return;
            _pendingTask = (input.TaskText, _pendingVoiceText == input.TaskText);
            _pendingVoiceText = null;
            _runStartedAt = requestedAt;
            _runMode = mode;
            _runTaskPreview = SecretRedactor.RedactTaskPreview(input.TaskText);
            await UpdateVoiceStreamingAsync();
            RunButton.IsEnabled = false;
            StopButton.IsEnabled = true;
            SetOverlayState(OverlayState.Thinking);
            if (!_processController.IsRunning)
            {
                _sessionReady = false;
                _sessionRequest = request;
                ConnectionStatusText.Text = "Connecting";
                await _processController.StartAsync(request);
                AppendDiagnostic("Opening persistent client session; waiting for provider and disclosure checks.");
            }
            else if (_sessionReady)
            {
                await SendPendingTaskAsync();
            }
        }
        catch (Exception ex)
        {
            AppendDiagnostic($"Unable to start client: {ex.Message}");
            AppendDiagnostic("Recovery: no active client is retained; verify the bundled executable and brain availability, then retry.");
            ConnectionStatusText.Text = "Start failed";
            RecoveryTextBlock.Text = "Recovery: correct the client/brain setup and retry. No process remains active.";
            SetOverlayState(OverlayState.Error);
            _pendingTask = null;
            FinalizeRun("Error");
            RunButton.IsEnabled = true;
            StopButton.IsEnabled = _processController.IsRunning;
        }
    }

    private async Task SendPendingTaskAsync()
    {
        if (!_sessionReady || _pendingTask is not { } pending
            || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
            return;
        _pendingTask = null;
        try
        {
            await EnableMemoryForRequestAsync();
            await _processController.SendTextAsync(pending.Text, pending.Spoken);
            ConnectionStatusText.Text = "Connected · working";
            TaskStatusTextBlock.Text = "Task submitted";
            SetOverlayState(OverlayState.Working);
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Task submission failed: " + ex.Message);
            FinishTask("Error");
            await CloseSessionAsync();
        }
    }

    private async void OnStopClicked(object sender, RoutedEventArgs e)
    {
        CancelRecovery();
        _voiceRunTimer.Stop();
        await StopProcessAsync();
    }

    private Task StopProcessAsync()
    {
        if (_stopTask is not null)
        {
            return _stopTask;
        }

        _stopTask = StopProcessCoreAsync();
        var stopTask = _stopTask;
        _ = stopTask.ContinueWith(
            _ =>
            {
                if (ReferenceEquals(_stopTask, stopTask))
                {
                    _stopTask = null;
                    _ = UpdateVoiceStreamingAsync();
                }
            },
            CancellationToken.None,
            TaskContinuationOptions.ExecuteSynchronously,
            TaskScheduler.FromCurrentSynchronizationContext());
        return stopTask;
    }

    private async Task StopProcessCoreAsync()
    {
        try
        {
            await CancelHoldAsync();
            ClearVoiceDraft();
            _steeringTransition = false;
            DismissConfirmation();
            _overlayWindow?.ClearMarks();
            InterruptReplySpeech();
            _pendingTask = null;
            ClearPendingVoiceAudio();
            _pendingVoiceText = null;
            _audioStreaming = false;
            _audioTranscribing = false;
            _audioInputPending = false;
            await _alwaysOnVoice.SetStreamingAsync(false);
            if (!_sessionReady || !_processController.IsRunning)
            {
                await CloseSessionAsync();
                return;
            }
            _stopAcknowledged = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            await _processController.StopNowAsync();
            await _stopAcknowledged.Task.WaitAsync(TimeSpan.FromSeconds(4));
            FinishTask("Stopped");
            RecoveryTextBlock.Text = "Task stopped; the conversation can resume with a new request.";
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Session stop did not acknowledge: " + ex.Message);
            await CloseSessionAsync();
        }
        finally
        {
            _stopAcknowledged = null;
            RunButton.IsEnabled = true;
            StopButton.IsEnabled = _sessionReady;
        }
    }

    private async Task CloseSessionAsync()
    {
        CaptureStatusTextBlock.Text = "Capture: awaiting observation";
        CancelRecovery();
        if (_closingSession) return;
        _closingSession = true;
        await CancelHoldAsync();
        ClearPendingVoiceAudio();
        ClearVoiceDraft();
        _steeringTransition = false;
        DismissConfirmation();
        _overlayWindow?.ClearMarks();
        InterruptReplySpeech();
        _sessionReady = false;
        _localAudioApproved = false;
        _audioPipelineFailed = false;
        _audioStreaming = false;
        _audioTranscribing = false;
        _audioInputPending = false;
        _sessionRequest = null;
        _pendingTask = null;
        _voiceRunTimer.Stop();
        try
        {
            await UpdateVoiceStreamingAsync();
            await _processController.StopAsync();
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Session close: " + ex.Message);
        }
        finally
        {
            _closingSession = false;
            if (SelectedMode() == ShellMode.Drive)
                ClearDriveConsent();
            BackgroundScreenConsentCheckBox.IsChecked = false;
            FinishTask("Stopped");
            ConnectionStatusText.Text = "Disconnected";
            StopButton.IsEnabled = false;
        }
    }

    private async void OnSessionSettingChanged(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded) return;
        await CancelHoldAsync();
        _voiceRunTimer.Stop();
        ClearDriveConsent();
        BackgroundScreenConsentCheckBox.IsChecked = false;
        UpdateBackgroundConsentVisibility();
        DisclosureAcceptedCheckBox.IsChecked = false;
        if (_processController.IsRunning && !_closingSession)
            await CloseSessionAsync();
    }

    private async void OnDisclosureRevoked(object sender, RoutedEventArgs e)
    {
        await CancelHoldAsync();
        CancelRecovery();
        ClearDriveConsent();
        BackgroundScreenConsentCheckBox.IsChecked = false;
        if (_processController.IsRunning && !_closingSession)
            await CloseSessionAsync();
    }

    private void UpdateBackgroundConsentVisibility()
    {
        if (BackgroundScreenConsentPanel is not null && PrivateAppTextBox is not null)
            BackgroundScreenConsentPanel.Visibility = SelectedMode() == ShellMode.Background
                && string.IsNullOrWhiteSpace(PrivateAppTextBox.Text) ? Visibility.Visible : Visibility.Collapsed;
    }

    private async void OnBackgroundScreenConsentChanged(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || SelectedMode() != ShellMode.Background
            || !string.IsNullOrWhiteSpace(PrivateAppTextBox.Text)) return;
        if (!BackgroundScreenConsentCheckBox.IsChecked.GetValueOrDefault())
        {
            DisclosureAcceptedCheckBox.IsChecked = false;
            if (_processController.IsRunning && !_closingSession)
                await CloseSessionAsync();
        }
        else if (DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault() && !_processController.IsRunning)
            OnDisclosureGranted(sender, e);
    }

    private async void OnDriveConsentChanged(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || SelectedMode() != ShellMode.Drive
            || (ReferenceEquals(sender, DesktopDriveConsentCheckBox) != DesktopDriveSelected())) return;
        if (!DriveConsentAccepted())
        {
            DisclosureAcceptedCheckBox.IsChecked = false;
            if (_processController.IsRunning && !_closingSession)
                await CloseSessionAsync();
        }
        else if (DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault() && !_processController.IsRunning)
            OnDisclosureGranted(sender, e);
    }

    private async void OnDisclosureGranted(object sender, RoutedEventArgs e)
    {
        if (!IsLoaded || _closingSession || _processController.IsRunning) return;
        CancelRecovery();
        if (SelectedProvider() == "chatgpt" && !await EnsureChatGPTPlanAsync()) return;
        if (!DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault() || _processController.IsRunning) return;
        if (!TryPrepareSession(out var request)) return;
        await StartSessionAsync(request!);
    }

    private bool TryPrepareSession(out ProcessLaunchRequest? request)
    {
        request = null;
        if (!TryReadSettings(out var settings)) return false;
        var input = new ShellInputSnapshot(
            "session setup", SelectedMode(), DateTimeOffset.UtcNow,
            settings.BrainEndpoint, settings.Seconds,
            SelectedPrivateApp(), true,
            settings.Provider, settings.Model, settings.MicrophoneDeviceId,
            !DesktopDriveSelected() && DriveConsentCheckBox.IsChecked.GetValueOrDefault(),
            BackgroundScreenConsentCheckBox.IsChecked.GetValueOrDefault(),
            DesktopDriveSelected() && DesktopDriveConsentCheckBox.IsChecked.GetValueOrDefault(),
            settings.ActionRatePerMinute);
        if (!_commandProvider.TryCreateLaunchRequest(input, out request, out var diagnostic) || request is null)
        {
            AppendDiagnostic(diagnostic);
            return false;
        }
        return true;
    }

    private async Task StartSessionAsync(ProcessLaunchRequest request)
    {
        CaptureStatusTextBlock.Text = "Capture: awaiting observation";
        _sessionRequest = request;
        _sessionReady = false;
        _localAudioApproved = false;
        _audioPipelineFailed = false;
        ConnectionStatusText.Text = "Connecting";
        try
        {
            await _processController.StartAsync(request);
        }
        catch (Exception ex)
        {
            _sessionRequest = null;
            AppendDiagnostic("Session startup: " + ex.Message);
            ConnectionStatusText.Text = "Connection failed";
            if (_reconnectAttempt > 0)
                _ = RecoverSessionAsync(request);
        }
    }

    private void CancelRecovery()
    {
        var scheduled = _reconnectCancellation;
        _reconnectCancellation = null;
        scheduled?.Cancel();
        _reconnectAttempt = 0;
    }

    private async Task RecoverSessionAsync(ProcessLaunchRequest previous)
    {
        if (_exiting || _closingSession || _stopTask is not null
            || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault()) return;
        var attempt = ++_reconnectAttempt;
        if (ReconnectPolicy.DelayBefore(attempt) is not { } delay)
        {
            CancelRecovery();
            StopButton.IsEnabled = false;
            RecoveryTextBlock.Text = "Connection could not be restored. Send a new request to retry.";
            return;
        }
        using var cancellation = new CancellationTokenSource();
        _reconnectCancellation = cancellation;
        RecoveryTextBlock.Text = $"Reconnecting ({attempt}/{ReconnectPolicy.Tries})...";
        ConnectionStatusText.Text = "Reconnecting";
        StopButton.IsEnabled = true;
        try
        {
            await Task.Delay(delay, cancellation.Token);
            if (cancellation.IsCancellationRequested || _exiting || _closingSession
                || _processController.IsRunning || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
                return;
            if (!TryPrepareSession(out var request) || !previous.MatchesSession(request!))
            {
                DisclosureAcceptedCheckBox.IsChecked = false;
                RecoveryTextBlock.Text = "Session settings or target changed. Acknowledge the disclosure again.";
                return;
            }
            await StartSessionAsync(request!);
        }
        catch (OperationCanceledException)
        {
        }
        finally
        {
            if (ReferenceEquals(_reconnectCancellation, cancellation))
                _reconnectCancellation = null;
        }
    }

    private void FinishTask(string outcome)
    {
        ClearVoiceDraft();
        _pendingTask = null;
        if (outcome == "Stopped")
        {
            ClearPendingVoiceAudio();
            _audioInputPending = false;
            _audioStreaming = false;
            _audioTranscribing = false;
        }
        _audioTask = false;
        _activeTaskId = null;
        if (_runStartedAt.HasValue)
            FinalizeRun(outcome);
        if (outcome != "Steered") _steeringTransition = false;
        RunButton.IsEnabled = !_audioInputPending && !_audioStreaming && !_audioTranscribing && !_steeringTransition;
        RunButton.Content = "Run";
        StopButton.IsEnabled = _sessionReady;
        TaskStatusTextBlock.Text = "Task: " + outcome;
        ConnectionStatusText.Text = _sessionReady ? (_steeringTransition ? "Connected · steering" : "Connected · ready") : "Disconnected";
        SetOverlayState(outcome == "Steered" ? OverlayState.Thinking : outcome == "Done" ? OverlayState.Done
            : outcome == "Stopped" ? OverlayState.Paused : OverlayState.Error);
        _ = UpdateVoiceStreamingAsync();
    }

    // Let the page scroll when an inner text/list scroller reaches its edge.
    // Closed combo boxes should not change the model/mode under the wheel.
    private void OnTabPreviewMouseWheel(object sender, System.Windows.Input.MouseWheelEventArgs e)
    {
        var source = e.OriginalSource as DependencyObject;
        ScrollViewer? scroll = null;
        var inCombo = false;
        while (source is not null && source != MainTabs)
        {
            if (source is System.Windows.Controls.ComboBox combo && !combo.IsDropDownOpen) inCombo = true;
            if (source is ScrollViewer candidate)
            {
                var canMove = e.Delta > 0 ? candidate.VerticalOffset > 0
                    : candidate.VerticalOffset < candidate.ScrollableHeight;
                if (canMove && !inCombo)
                {
                    scroll = candidate;
                    break;
                }
            }
            source = source is System.Windows.Media.Visual or System.Windows.Media.Media3D.Visual3D
                ? System.Windows.Media.VisualTreeHelper.GetParent(source)
                : LogicalTreeHelper.GetParent(source);
        }
        if (scroll is null && MainTabs.SelectedItem is TabItem { Content: ScrollViewer outer })
            scroll = outer;
        if (scroll is null) return;
        e.Handled = true;
        scroll.ScrollToVerticalOffset(scroll.VerticalOffset - e.Delta / 120.0 * (scroll.CanContentScroll ? 3 : 54));
    }

    private void OnModeChanged(object sender, SelectionChangedEventArgs e)
    {
        if (ModeNote is null || ModeComboBox.SelectedItem is not ComboBoxItem item)
        {
            return;
        }

        ModeNote.Text = item.Tag switch
        {
            "DryRun" => "Plans actions without sending input.",
            "Background" => "Background: choose a private app, or separately approve screen-wide Background.",
            "Guide" => "Shows guidance and annotations without performing input.",
            "Drive" => "Private Drive: select one visible app and approve this session.",
            "DriveDesktop" => "Desktop Drive: separate permission allows free movement between eligible desktop apps.",
            _ => ""
        };
        if (DriveConsentPanel is not null)
            DriveConsentPanel.Visibility = item.Tag as string == "Drive" ? Visibility.Visible : Visibility.Collapsed;
        if (DesktopDriveConsentPanel is not null)
            DesktopDriveConsentPanel.Visibility = DesktopDriveSelected() ? Visibility.Visible : Visibility.Collapsed;
        if (PrivateAppPanel is not null)
            PrivateAppPanel.Visibility = DesktopDriveSelected() ? Visibility.Collapsed : Visibility.Visible;
        UpdateBackgroundConsentVisibility();
    }

    private bool DesktopDriveSelected() =>
        (ModeComboBox.SelectedItem as ComboBoxItem)?.Tag as string == "DriveDesktop";

    private string? SelectedPrivateApp() =>
        DesktopDriveSelected() || string.IsNullOrWhiteSpace(PrivateAppTextBox.Text) ? null : PrivateAppTextBox.Text.Trim();

    private bool DriveConsentAccepted() => DesktopDriveSelected()
        ? DesktopDriveConsentCheckBox.IsChecked.GetValueOrDefault()
        : DriveConsentCheckBox.IsChecked.GetValueOrDefault();

    private void ClearDriveConsent()
    {
        DriveConsentCheckBox.IsChecked = false;
        DesktopDriveConsentCheckBox.IsChecked = false;
    }

    private ShellMode SelectedMode()
    {
        return ((ModeComboBox.SelectedItem as ComboBoxItem)?.Tag as string) switch
        {
            "Background" => ShellMode.Background,
            "Guide" => ShellMode.Guide,
            "Drive" or "DriveDesktop" => ShellMode.Drive,
            _ => ShellMode.DryRun
        };
    }

    private void OnApplyOverlayClicked(object sender, RoutedEventArgs e)
    {
        if (!string.IsNullOrWhiteSpace(SafetyTargetTextBox.Text)
            && !SafetyTargetPreview.TryParse(SafetyTargetTextBox.Text, out _))
        {
            AppendDiagnostic("Safety preview not applied: use x,y,width,height | label, or clear the target.");
            SafetyStatusTextBlock.Text = "Safety: preview format needs attention";
            return;
        }

        var state = SelectedOverlayState();
        _overlaySuppressed = false;
        SetOverlayState(state);
        AppendDiagnostic($"Overlay state set to {state.DisplayName()}; capture-excluded target preview applied if supplied.");
    }

    private void OnHideOverlayClicked(object sender, RoutedEventArgs e)
    {
        _overlaySuppressed = true;
        DismissAnnotations();
        _overlayWindow?.HideOverlay();
        AppendDiagnostic("Overlay hidden.");
    }

    private void OnClearOverlayTargetClicked(object sender, RoutedEventArgs e) => DismissAnnotations();

    public void DismissAnnotations()
    {
        SafetyTargetTextBox.Clear();
        _overlayWindow?.ClearCompanionAnnotations();
        SafetyStatusTextBlock.Text = "Safety: no active target preview";
        AppendDiagnostic("Companion annotations cleared.");
    }

    private OverlayState SelectedOverlayState()
    {
        return ((OverlayStateComboBox.SelectedItem as ComboBoxItem)?.Tag as string) switch
        {
            "Listening" => OverlayState.Listening,
            "Thinking" => OverlayState.Thinking,
            "Working" => OverlayState.Working,
            "Waiting" => OverlayState.Waiting,
            "Paused" => OverlayState.Paused,
            "Error" => OverlayState.Error,
            "Done" => OverlayState.Done,
            _ => OverlayState.Idle
        };
    }

    private void SetOverlayState(OverlayState state, string? detail = null)
    {
        _currentOverlayState = state;
        if (_overlaySuppressed) return;
        EnsureOverlayWindow().SetState(state, SafetyTargetTextBox.Text, detail);
    }

    private ClickThroughOverlayWindow EnsureOverlayWindow()
    {
        _overlayWindow ??= new ClickThroughOverlayWindow();
        if (!_overlayWindow.IsVisible)
        {
            _overlayWindow.Left = SystemParameters.VirtualScreenLeft;
            _overlayWindow.Top = SystemParameters.VirtualScreenTop;
            _overlayWindow.Width = SystemParameters.VirtualScreenWidth;
            _overlayWindow.Height = SystemParameters.VirtualScreenHeight;
            _overlayWindow.Show();
        }
        return _overlayWindow;
    }

    private async void OnCheckBrainClicked(object sender, RoutedEventArgs e)
    {
        if (!TryReadSettings(out var settings))
        {
            return;
        }

        ConnectionStatusText.Text = "Checking brain";
        var result = await _brainRecovery.ProbeAsync(settings.BrainEndpoint);
        AppendDiagnostic(result.Summary);
        ConnectionDetailTextBlock.Text = result.Reachable ? "Connection: brain reachable" : "Connection: brain unavailable";
        ConnectionStatusText.Text = result.Reachable ? "Brain ready" : "Brain recovery needed";
        RecoveryTextBlock.Text = result.Reachable
            ? "Recovery: the brain endpoint accepted a TCP connection; Run will perform the full protocol handshake."
            : "Recovery: use Start bundled brain, wait briefly, then Check brain again. No media was sent.";
        SetOverlayState(result.Reachable ? OverlayState.Idle : OverlayState.Error);
    }

    private async void OnStartBrainClicked(object sender, RoutedEventArgs e)
    {
        if (!TryReadSettings(out var settings)
            || !ShellSafetyBoundary.TryValidateEndpoint(settings.BrainEndpoint, out _))
        {
            AppendDiagnostic("Brain recovery: enter a valid brain endpoint and duration.");
            return;
        }
        if (settings.Provider == "chatgpt")
        {
            if (DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
                OnDisclosureGranted(sender, e);
            else
                AppendDiagnostic("Acknowledge the named ChatGPT plan disclosure under Run status to start the owned brain.");
            return;
        }
        var probe = await _brainRecovery.ProbeAsync(settings.BrainEndpoint);
        if (probe.Reachable)
        {
            AppendDiagnostic("A brain is already listening. Its provider is fixed at startup; check the session privacy status to identify it.");
            ConnectionStatusText.Text = "Brain already running";
            return;
        }
        if (_brainRecovery.TryStartBundledBrain(settings, out var diagnostic))
        {
            AppendDiagnostic(diagnostic);
            RecoveryTextBlock.Text = "Recovery: bundled brain start requested; Check brain before Run.";
            ConnectionStatusText.Text = "Brain starting";
        }
        else
        {
            AppendDiagnostic("Brain recovery: " + diagnostic);
            RecoveryTextBlock.Text = "Recovery: install or start the bundled brain, then Check brain.";
            ConnectionStatusText.Text = "Brain unavailable";
        }
    }

    private async void OnProviderSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!IsLoaded)
        {
            return;
        }
        DisclosureAcceptedCheckBox.IsChecked = false;
        ClearDriveConsent();
        BackgroundScreenConsentCheckBox.IsChecked = false;
        if (e.RemovedItems.OfType<ComboBoxItem>().FirstOrDefault()?.Tag as string == "ollama"
            && ShellSafetyBoundary.IsSafeSettingValue(ModelTextBox.Text))
            _lastOllamaModel = ModelTextBox.Text.Trim();
        if (e.RemovedItems.OfType<ComboBoxItem>().FirstOrDefault()?.Tag as string == "chatgpt"
            && ShellSafetyBoundary.IsSafeSettingValue(ModelTextBox.Text))
            _lastChatGPTModel = ModelTextBox.Text.Trim();
        if (SelectedProvider() == "chatgpt")
        {
            ModelTextBox.ItemsSource = ChatGPTModelChoices;
            ModelTextBox.Text = _lastChatGPTModel ?? "gpt-6-luna";
        }
        else if (SelectedProvider() == "ollama")
        {
            ModelTextBox.Text = _lastOllamaModel ?? "";
        }
        UpdateProviderDisclosure();
        await RefreshOllamaModelsAsync();
        if (SelectedProvider() == "chatgpt")
            await RefreshChatGPTPlanAsync();
    }

    private void OnModelTextChanged(object sender, TextChangedEventArgs e)
    {
        if (IsLoaded && !_refreshingModels)
        {
            DisclosureAcceptedCheckBox.IsChecked = false;
            ClearDriveConsent();
            BackgroundScreenConsentCheckBox.IsChecked = false;
            if (SelectedProvider() == "ollama" && ShellSafetyBoundary.IsSafeSettingValue(ModelTextBox.Text))
                _lastOllamaModel = ModelTextBox.Text.Trim();
            if (SelectedProvider() == "chatgpt" && ShellSafetyBoundary.IsSafeSettingValue(ModelTextBox.Text))
                _lastChatGPTModel = ModelTextBox.Text.Trim();
        }
    }

    private void UpdateProviderDisclosure()
    {
        var chatgpt = SelectedProvider() == "chatgpt";
        ChatGPTPlanPanel.Visibility = chatgpt ? Visibility.Visible : Visibility.Collapsed;
        RefreshModelsButton.Visibility = SelectedProvider() == "ollama" ? Visibility.Visible : Visibility.Collapsed;
        OllamaModelsStatusTextBlock.Visibility = RefreshModelsButton.Visibility;
        DisclosureTextBlock.Text = chatgpt
            ? "Your ChatGPT plan uses the signed-in Codex CLI. OpenAI receives permitted screen frames, UI Automation context, task text and speech transcripts, and enabled Memory (standing preferences and recent tasks) for planning. Raw microphone audio stays in the local WinFall brain and Parakeet transcription; the planner does not receive it. Dry-run plans input without posting it."
            : "WinFall may use UI Automation, capture screen frames and process local speech for the selected brain. If Memory is enabled, recent user tasks and preferences are available to the selected model. Hosted providers may receive screen and task data. A private target narrows capture scope. Dry-run plans input without posting it.";
    }

    private async void OnCheckChatGPTPlanClicked(object sender, RoutedEventArgs e) =>
        await RefreshChatGPTPlanAsync();

    private async Task<ChatGPTPlanStatus> RefreshChatGPTPlanAsync()
    {
        if (_chatGPTStatusTask is null)
            _chatGPTStatusTask = _chatGPTPlan.CheckAsync();
        var check = _chatGPTStatusTask;
        ChatGPTPlanStatusTextBlock.Text = "Checking your existing Codex sign-in…";
        var status = await check;
        if (ReferenceEquals(_chatGPTStatusTask, check))
            _chatGPTStatusTask = null;
        ChatGPTPlanStatusTextBlock.Text = status.Description;
        return status;
    }

    private async Task<bool> EnsureChatGPTPlanAsync()
    {
        var status = await RefreshChatGPTPlanAsync();
        if (SelectedProvider() != "chatgpt") return false;
        if (status.SignedIn) return true;
        DisclosureAcceptedCheckBox.IsChecked = false;
        RecoveryTextBlock.Text = status.Description;
        AppendDiagnostic(status.Description);
        return false;
    }

    private async void OnRefreshModelsClicked(object sender, RoutedEventArgs e) =>
        await RefreshOllamaModelsAsync();

    private async Task RefreshOllamaModelsAsync()
    {
        var isOllama = SelectedProvider() == "ollama";
        RefreshModelsButton.IsEnabled = isOllama && !_refreshingModels;
        if (!isOllama)
        {
            OllamaModelsStatusTextBlock.Text = SelectedProvider() == "chatgpt"
                ? "Default uses your existing Codex model configuration."
                : "Choose Ollama (local) to list installed models.";
            return;
        }
        if (_refreshingModels)
        {
            return;
        }

        _refreshingModels = true;
        RefreshModelsButton.IsEnabled = false;
        OllamaModelsStatusTextBlock.Text = "Finding installed Ollama models…";
        try
        {
            var models = await OllamaModelCatalog.ListAsync();
            if (SelectedProvider() != "ollama")
            {
                return;
            }

            var previous = ModelTextBox.Text;
            ModelTextBox.ItemsSource = models;
            if (models.Contains(previous, StringComparer.Ordinal))
            {
                ModelTextBox.SelectedItem = previous;
            }
            else
            {
                ModelTextBox.Text = previous == "local-default" ? "" : previous;
            }
            OllamaModelsStatusTextBlock.Text = models.Length == 0
                ? "No local models found. Install a model in Ollama, then refresh."
                : $"{models.Length} installed models. Select a model for the next run.";
        }
        catch (Exception ex) when (ex is System.Net.Http.HttpRequestException or TaskCanceledException
            or JsonException or InvalidOperationException)
        {
            if (SelectedProvider() == "ollama")
            {
                OllamaModelsStatusTextBlock.Text = "Ollama models unavailable. Start the local Ollama service, then refresh.";
                AppendDiagnostic("Ollama model discovery: " + ex.GetType().Name);
            }
        }
        finally
        {
            _refreshingModels = false;
            RefreshModelsButton.IsEnabled = SelectedProvider() == "ollama";
        }
    }

    private async void OnValidateProviderClicked(object sender, RoutedEventArgs e)
    {
        if (SelectedProvider() == "chatgpt")
        {
            var planStatus = await RefreshChatGPTPlanAsync();
            SettingsStatusTextBlock.Text = planStatus.Description;
            return;
        }
        if (!TryReadSettings(out var settings))
        {
            return;
        }

        var snapshot = new ShellInputSnapshot(
            "provider validation",
            ShellMode.DryRun,
            DateTimeOffset.UtcNow,
            settings.BrainEndpoint,
            settings.Seconds,
            null,
            DisclosureAcknowledged: true,
            Provider: settings.Provider,
            Model: settings.Model,
            MicrophoneDeviceId: settings.MicrophoneDeviceId,
            ActionRatePerMinute: settings.ActionRatePerMinute);
        var result = ShellSafetyBoundary.Validate(snapshot);
        SettingsStatusTextBlock.Text = result.IsValid ? "Provider/model setup is valid." : "Provider/model setup needs attention.";
        AppendDiagnostic("Provider validation: " + result.Diagnostic);
        OnboardingTextBlock.Text = result.IsValid
            ? "Setup validated: review the capture and hosted-service disclosure before every run."
            : "Setup needs attention: choose a provider, model, and safe brain endpoint.";
    }

    private async void OnRefreshMicrophonesClicked(object sender, RoutedEventArgs e)
    {
        await RefreshMicrophonesAsync();
        AppendDiagnostic("Microphone list refreshed; no microphone was opened or recorded.");
    }

    private async Task RefreshMicrophonesAsync()
    {
        if (_refreshingMicrophones) return;
        _refreshingMicrophones = true;
        MicrophoneComboBox.IsEnabled = false;
        try
        {
            var devices = await MicrophoneDeviceService.EnumerateAsync();
            MicrophoneComboBox.Items.Clear();
            foreach (var device in devices)
                MicrophoneComboBox.Items.Add(device);
            var selected = devices.FirstOrDefault(device => device.Id == _microphoneDeviceId);
            if (selected is null)
            {
                selected = new MicrophoneDevice(_microphoneDeviceId, "Saved microphone unavailable — choose another input");
                MicrophoneComboBox.Items.Add(selected);
            }
            MicrophoneComboBox.SelectedItem = selected;
        }
        finally
        {
            _refreshingMicrophones = false;
            MicrophoneComboBox.IsEnabled = true;
        }
    }

    private async void OnMicrophoneSelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_refreshingMicrophones || !IsLoaded
            || MicrophoneComboBox.SelectedItem is not MicrophoneDevice selected
            || selected.Id == _microphoneDeviceId) return;
        _microphoneDeviceId = selected.Id;
        if (!_settingsStore.TrySaveMicrophonePreference(selected.Id, out var diagnostic))
            AppendDiagnostic("Microphone preference: " + diagnostic);
        if (!_alwaysOnVoice.IsRunning) return;
        MicrophoneComboBox.IsEnabled = false;
        TalkButton.IsEnabled = false;
        _voiceStopping = true;
        ClearPendingVoiceAudio();
        try
        {
            await CancelHoldAsync();
            if (_audioStreaming || _audioTranscribing)
                await StopProcessAsync();
            await _alwaysOnVoice.StopAsync();
            _voiceStopping = false;
            await StartAlwaysOnVoiceAsync();
        }
        catch (Exception ex)
        {
            TalkStatusTextBlock.Text = "Selected microphone unavailable; check the device and press Listen.";
            AppendDiagnostic("Microphone switch failed: " + ex.GetType().Name);
        }
        finally
        {
            _voiceStopping = false;
            MicrophoneComboBox.IsEnabled = true;
            TalkButton.IsEnabled = true;
        }
    }

    private async void OnReconnectClicked(object sender, RoutedEventArgs e)
    {
        LiveStatusTextBlock.Text = "Live: reconnecting; no capture is sent by this probe.";
        SetOverlayState(OverlayState.Thinking);
        var result = await _brainRecovery.ProbeAsync(BrainEndpointTextBox.Text);
        LiveStatusTextBlock.Text = result.Reachable
            ? "Live: brain reachable; client capability negotiation is pending."
            : "Live: reconnect failed; use Start bundled brain and retry.";
        ConnectionDetailTextBlock.Text = result.Reachable ? "Connection: reconnect probe succeeded" : "Connection: reconnect unavailable";
        AppendDiagnostic("Live reconnect: " + result.Summary);
        SetOverlayState(result.Reachable ? OverlayState.Listening : OverlayState.Error);
    }

    private void OnProcessOutputReceived(object? sender, ProcessOutputEventArgs e)
    {
        Dispatcher.BeginInvoke(() =>
        {
            if (e.SessionGeneration != _processController.SessionGeneration) return;
            var parsedAsStructured = StructuredEventParser.TryParse(e.Text, out var parsed);
            if (parsedAsStructured)
            {
                AppendDiagnostic(FreefallOutputParser.DisplayText(e.Kind, e.Text, parsed!));
            }
            else
            {
                // Older clients still emit human-readable lines. Keep that
                // parser as the safe compatibility path; it redacts before
                // the line reaches the diagnostics box.
                var legacy = FreefallOutputParser.Parse(e.Kind, e.Text);
                AppendDiagnostic(FreefallOutputParser.DisplayText(e.Kind, e.Text, legacy));
                if (StructuredEventParser.LooksLikeEnvelope(e.Text))
                {
                    AppendDiagnostic("Structured event was not accepted; retained the safe legacy diagnostic parser.");
                }

                parsed = legacy;
            }

            ApplyProcessEvent(parsed!);
        });
    }

    private void OnProcessExited(object? sender, ProcessExitedEventArgs e)
    {
        Dispatcher.BeginInvoke(() =>
        {
            if (e.SessionGeneration != _processController.SessionGeneration) return;
            _ = CancelHoldAsync();
            var previous = _sessionRequest;
            var recover = _sessionReady || _reconnectAttempt > 0;
            _voiceRunTimer.Stop();
            _pendingVoiceText = null;
            InterruptReplySpeech();
            _sessionReady = false;
            DismissConfirmation();
            _overlayWindow?.ClearMarks();
            UpdateTaskActionButtons();
            _localAudioApproved = false;
            ClearPendingVoiceAudio();
            _audioStreaming = false;
            _audioTranscribing = false;
            _audioInputPending = false;
            _audioTask = false;
            _steeringTransition = false;
            _ = UpdateVoiceStreamingAsync();
            _sessionRequest = null;
            _pendingTask = null;
            _stopAcknowledged?.TrySetResult();
            if (e.StopRequested)
            {
                AppendDiagnostic("Client exited during the requested Stop; the controller is finishing cleanup.");
                return;
            }

            var outcome = "Error";
            ConnectionStatusText.Text = $"Exited ({e.ExitCode?.ToString() ?? "unknown"})";
            RunButton.IsEnabled = true;
            RunButton.Content = "Run";
            StopButton.IsEnabled = false;
            RecoveryTextBlock.Text = "The connection closed. Submit a new request to reconnect.";
            AppendDiagnostic($"Recovery: client exited with {e.ExitCode?.ToString() ?? "unknown"}; process cleanup is complete.");
            SetOverlayState(OverlayState.Error);
            if (_runStartedAt.HasValue)
            {
                FinalizeRun(outcome);
            }
            if (previous?.Arguments.Contains("--private-drive-consent") == true
                || previous?.Arguments.Contains("--desktop-drive-consent") == true)
            {
                ClearDriveConsent();
                DisclosureAcceptedCheckBox.IsChecked = false;
                RecoveryTextBlock.Text = "Drive ended. Acknowledge the privacy and applicable Drive disclosures again.";
            }
            else if (previous?.Arguments.Contains("--background-screen-consent") == true)
            {
                BackgroundScreenConsentCheckBox.IsChecked = false;
                DisclosureAcceptedCheckBox.IsChecked = false;
                RecoveryTextBlock.Text = "Screen-wide Background ended. Acknowledge its separate disclosure again.";
            }
            else if (recover && previous is not null)
                _ = RecoverSessionAsync(previous);
        });
    }

    private void ApplyProcessEvent(FreefallUiEvent processEvent)
    {
        _activityTimeline.Record(processEvent);
        switch (processEvent)
        {
            case FreefallUiEvent.ConnectionEstablished connected:
                CaptureStatusTextBlock.Text = "Capture: awaiting observation";
                ConnectionDetailTextBlock.Text = $"Connection: session {connected.SessionId} · {connected.Brain}";
                ConnectionStatusText.Text = _processController.IsRunning ? "Running · connected" : "Connected";
                break;
            case FreefallUiEvent.BrainVerification verification:
                ConnectionDetailTextBlock.Text = verification.Verified
                    ? "Connection: brain verified for this launch"
                    : "Connection: brain ownership was not verified";
                break;
            case FreefallUiEvent.PrivacyDisclosure disclosure:
                DisclosureStatusTextBlock.Text = disclosure.Summary;
                _localAudioApproved = disclosure.VoiceLocal
                    && (disclosure.Provider?.StartsWith("ollama:", StringComparison.OrdinalIgnoreCase) == true
                        || disclosure.Provider?.StartsWith("chatgpt:", StringComparison.OrdinalIgnoreCase) == true)
                    && disclosure.Decider == "local"
                    && _sessionRequest?.Arguments.Contains("--expected-provider") == true;
                break;
            case FreefallUiEvent.ConnectionInfo info:
                ConnectionDetailTextBlock.Text = "Connection: " + info.Summary;
                break;
            case FreefallUiEvent.CommandAcknowledgement acknowledgement:
                TaskStatusTextBlock.Text = "Task: " + acknowledgement.Summary;
                if (!acknowledgement.Succeeded)
                    SafetyStatusTextBlock.Text = "Safety: the client reported an unsuccessful command.";
                break;
            case FreefallUiEvent.CaptureState capture:
                CaptureStatusTextBlock.Text = capture.Captured
                    ? "Capture: available" : "Capture: held; waiting for an approved frame";
                break;
            case FreefallUiEvent.OnsetCapture:
                break;
            case FreefallUiEvent.TaskProgress progress:
                TaskStatusTextBlock.Text = "Task: " + progress.Summary;
                break;
            case FreefallUiEvent.TaskUpdate update:
                TaskStatusTextBlock.Text = $"Task {update.State}: {SecretRedactor.RedactTaskPreview(update.Title)}";
                UpdateSessionTask(update);
                if (update.State == "active" && update.Id != _activeTaskId)
                {
                    _activeTaskId = update.Id;
                    _steeringTransition = false;
                    _ = PromotePendingVoiceAsync();
                }
                if (update.State == "active" && !_runStartedAt.HasValue)
                {
                    _runStartedAt = DateTimeOffset.UtcNow;
                    _runMode = SelectedMode();
                    _runTaskPreview = SecretRedactor.RedactTaskPreview(update.Title);
                    RunButton.IsEnabled = false;
                    StopButton.IsEnabled = true;
                }
                if (update.State == "active" && CanSteerTask)
                {
                    RunButton.Content = "Steer";
                    RunButton.IsEnabled = true;
                }
                if (_audioTask && update.State == "active" && !string.IsNullOrWhiteSpace(update.Title))
                {
                    TaskTextBox.Text = update.Title;
                    _runTaskPreview = SecretRedactor.RedactTaskPreview(update.Title);
                }
                if (update.State == "active" && update.Origin == "user" && !string.IsNullOrWhiteSpace(update.Id)
                    && MemoryEnabledCheckBox.IsChecked.GetValueOrDefault() && !_memoryResumeOnNextRequest
                    && _rememberedTaskIds.Add(update.Id))
                {
                    if (!_memoryStore.TryRecord(update.Title, out var recorded, out var memoryDiagnostic))
                        AppendDiagnostic(memoryDiagnostic);
                    if (recorded)
                    {
                        _memoryResumeOnNextRequest = false;
                        RenderMemory();
                        _ = SendMemoryAsync(_memoryStore.SessionContext());
                    }
                }
                break;
            case FreefallUiEvent.CompanionLabel label:
                if (label.Label == "Speech partial")
                {
                    if (!_voiceStopping && !_exiting && !_suppressReplyAudio
                        && !string.IsNullOrWhiteSpace(label.Detail))
                        ShowVoiceDraft(label.Detail, "");
                    break;
                }
                if (label.Label == "Speech committed")
                {
                    ClearVoiceDraft();
                    _audioTranscribing = false;
                    _audioInputPending = false;
                    _ = UpdateVoiceStreamingAsync();
                    RunButton.Content = CanSteerTask ? "Steer" : "Run";
                    RunButton.IsEnabled = CanSteerTask || !_runStartedAt.HasValue;
                    break;
                }
                if (label.Label == "Early intent")
                {
                    SetOverlayState(OverlayState.Working, "Acting on a confirmed part of your request.");
                    break;
                }
                if (label.Label == "Steering")
                {
                    _steeringTransition = true;
                    RunButton.IsEnabled = false;
                    SetOverlayState(OverlayState.Thinking, "Applying your correction.");
                    break;
                }
                var state = label.Label switch
                {
                    "Listening" => _alwaysOnVoice.IsRunning ? OverlayState.Listening : OverlayState.Idle,
                    "Thinking" => OverlayState.Thinking,
                    "Working" => OverlayState.Working,
                    "Waiting for you" => OverlayState.Waiting,
                    "Paused" => OverlayState.Paused,
                    "Done" => OverlayState.Done,
                    "Error" => OverlayState.Error,
                    _ => OverlayState.Idle
                };
                SetOverlayState(state, label.Detail);
                break;
            case FreefallUiEvent.CompanionDrawing drawing:
                if (_sessionReady && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault() && !_overlaySuppressed)
                {
                    var mark = drawing.Mark;
                    if (_sessionRequest?.PrivateTarget is not null && mark.Clip.Count == 0
                        && mark.Kind is "draw" or "point" or "safety-preview")
                    {
                        AppendDiagnostic("Private companion geometry omitted because its target clip was unavailable.");
                        break;
                    }
                    EnsureOverlayWindow().ShowMark(mark);
                }
                break;
            case FreefallUiEvent.ConfirmationRequested confirmation:
                ShowConfirmation(confirmation);
                break;
            case FreefallUiEvent.ConfirmationResolved resolved:
                if (_confirmationPrompt?.ConfirmationId == resolved.Id)
                    DismissConfirmation();
                break;
            case FreefallUiEvent.AudioTaskSubmitted:
                ClearVoiceDraft();
                if (_runStartedAt.HasValue && (!_audioTask || _activeTaskId is not null))
                    FinalizeRun("Interrupted");
                _audioTask = true;
                _audioInputPending = false;
                _audioTranscribing = false;
                _activeTaskId = null;
                _runStartedAt = _audioRequestStartedAt;
                _runMode = SelectedMode();
                _runTaskPreview = "(voice request)";
                RunButton.Content = CanSteerTask ? "Steer" : "Run";
                RunButton.IsEnabled = CanSteerTask;
                StopButton.IsEnabled = true;
                _ = UpdateVoiceStreamingAsync();
                break;
            case FreefallUiEvent.SteeringSubmitted:
                _steeringTransition = true;
                RunButton.IsEnabled = false;
                SetOverlayState(OverlayState.Thinking, "Applying your correction.");
                break;
            case FreefallUiEvent.Reply reply:
                AnswerTextBox.Text = reply.Text;
                _overlayWindow?.ShowReply(reply.Text);
                _ = SpeakReplyAsync(reply.Text);
                break;
            case FreefallUiEvent.SessionReady:
                _ = HandleSessionReadyAsync();
                break;
            case FreefallUiEvent.TaskLifecycle task:
                if (task.State == "stopped")
                    _stopAcknowledged?.TrySetResult();
                FinishTask(task.State == "finished" ? "Done" : task.State == "stopped"
                    ? _steeringTransition ? "Steered" : "Stopped" : "Error");
                DismissConfirmation();
                UpdateTaskActionButtons();
                break;
            case FreefallUiEvent.SafetyNotice safety:
                SafetyStatusTextBlock.Text = "Safety: " + safety.Summary;
                if (safety.Severity == FreefallEventSeverity.Warning)
                {
                    RecoveryTextBlock.Text = "Recovery: review the safety diagnostic, then use Stop if the run should end.";
                }
                break;
            case FreefallUiEvent.Diagnostic diagnostic:
                if (diagnostic.Code == "busy")
                    RunButton.IsEnabled = CanSteerTask;
                if (diagnostic.Code is "audio_refused" or "audio_busy")
                {
                    _audioPipelineFailed = diagnostic.Code == "audio_refused";
                    ClearPendingVoiceAudio();
                    _audioStreaming = false;
                    _audioTranscribing = false;
                    _audioInputPending = false;
                    RunButton.IsEnabled = !_runStartedAt.HasValue;
                    _ = UpdateVoiceStreamingAsync();
                }
                if (diagnostic.Severity == FreefallEventSeverity.Error)
                {
                    ConnectionStatusText.Text = "Attention required";
                    RecoveryTextBlock.Text = "Recovery: review the diagnostic, correct setup or target state, then retry.";
                    SetOverlayState(OverlayState.Error);
                }
                else if (diagnostic.Source is "privacy" or "safety")
                {
                    SafetyStatusTextBlock.Text = $"Safety: {diagnostic.Summary}";
                }
                break;
            case FreefallUiEvent.Lifecycle lifecycle when lifecycle.Summary.StartsWith("Started ", StringComparison.OrdinalIgnoreCase):
                ConnectionDetailTextBlock.Text = "Connection: client process started; waiting for session events";
                break;
        }
    }

    private void ShowConfirmation(FreefallUiEvent.ConfirmationRequested confirmation)
    {
        if (!_sessionReady || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault())
        {
            if (_processController.IsRunning)
                _ = SendConfirmationAsync(confirmation.Id, false, _processController.SessionGeneration);
            return;
        }
        if (_confirmationPrompt is { } existing)
        {
            if (existing.ConfirmationId == confirmation.Id) return;
            _ = SendConfirmationAsync(existing.ConfirmationId, false, _processController.SessionGeneration);
            DismissConfirmation();
        }
        var generation = _processController.SessionGeneration;
        var prompt = new ConfirmationPromptWindow(confirmation.Id, confirmation.Summary, confirmation.CountdownSeconds);
        _confirmationPrompt = prompt;
        prompt.Answered += (_, response) =>
        {
            if (ReferenceEquals(_confirmationPrompt, prompt))
                _confirmationPrompt = null;
            _ = SendConfirmationAsync(response.Id, response.Approved, generation);
        };
        SafetyStatusTextBlock.Text = "Safety: waiting for your explicit approval or denial.";
        SetOverlayState(OverlayState.Waiting, confirmation.Summary);
        prompt.Show();
    }

    private async Task SendConfirmationAsync(string id, bool approved, long generation)
    {
        if (!_processController.IsRunning || generation != _processController.SessionGeneration) return;
        approved = approved && _sessionReady && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault()
            && (SelectedMode() != ShellMode.Drive || DriveConsentAccepted())
            && (SelectedMode() != ShellMode.Background || !string.IsNullOrWhiteSpace(PrivateAppTextBox.Text)
                || BackgroundScreenConsentCheckBox.IsChecked.GetValueOrDefault())
            && !_closingSession && !_exiting;
        try
        {
            await _processController.SendConfirmationAsync(id, approved);
            SafetyStatusTextBlock.Text = approved ? "Safety: approval sent." : "Safety: denied.";
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Safety response unavailable: " + ex.GetType().Name);
        }
    }

    private void DismissConfirmation()
    {
        var prompt = _confirmationPrompt;
        _confirmationPrompt = null;
        prompt?.Dismiss();
    }

    private void UpdateSessionTask(FreefallUiEvent.TaskUpdate update)
    {
        if (string.IsNullOrWhiteSpace(update.Id)) return;
        var selectedId = (SessionTasksListBox.SelectedItem as SessionTaskItem)?.Id;
        var item = new SessionTaskItem(update.Id, update.State, SecretRedactor.RedactTaskPreview(update.Title));
        var previous = _sessionTasks.FirstOrDefault(existing => existing.Id == update.Id);
        if (previous is not null)
            _sessionTasks[_sessionTasks.IndexOf(previous)] = item;
        else
            _sessionTasks.Insert(0, item);
        if (_sessionTasks.Count > 100)
            _sessionTasks.RemoveAt(_sessionTasks.Count - 1);
        if (selectedId == item.Id) SessionTasksListBox.SelectedItem = item;
        UpdateTaskActionButtons();
    }

    private void OnSessionTaskSelectionChanged(object sender, SelectionChangedEventArgs e) =>
        UpdateTaskActionButtons();

    private void UpdateTaskActionButtons()
    {
        if (ActivateTaskButton is null || DismissTaskButton is null || FinishTaskButton is null) return;
        var available = _sessionReady && DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault();
        var selected = SessionTasksListBox.SelectedItem as SessionTaskItem;
        ActivateTaskButton.IsEnabled = available && !_runStartedAt.HasValue
            && selected?.State is "queued" or "stopped";
        DismissTaskButton.IsEnabled = available && selected?.State is "queued" or "stopped" or "done";
        FinishTaskButton.IsEnabled = available && selected?.State == "active";
    }

    private async void OnTaskActionClicked(object sender, RoutedEventArgs e)
    {
        if (!_sessionReady || !DisclosureAcceptedCheckBox.IsChecked.GetValueOrDefault()
            || sender is not System.Windows.Controls.Button { Tag: string action, IsEnabled: true }
            || SessionTasksListBox.SelectedItem is not SessionTaskItem selected) return;
        try
        {
            await _processController.SendTaskActionAsync(action, selected.Id);
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Task action unavailable: " + ex.GetType().Name);
        }
    }

    private void AddHistory(string outcome)
    {
        var entry = new ShellHistoryEntry(
            _runStartedAt ?? DateTimeOffset.UtcNow,
            _runMode ?? SelectedMode(),
            outcome,
            _runTaskPreview ?? "(no task text)");
        _historyEntries.Insert(0, entry);
        if (_historyEntries.Count > ShellHistoryStore.MaxEntries)
        {
            _historyEntries.RemoveRange(ShellHistoryStore.MaxEntries, _historyEntries.Count - ShellHistoryStore.MaxEntries);
        }

        RenderHistory();
        if (!_historyStore.TrySave(_historyEntries, out var historyDiagnostic))
        {
            AppendDiagnostic("History recovery: " + historyDiagnostic);
        }
    }

    private void FinalizeRun(string outcome)
    {
        if (!_runStartedAt.HasValue)
        {
            return;
        }

        AddHistory(outcome);
        _runStartedAt = null;
        _runMode = null;
        _runTaskPreview = null;
    }

    private bool TryReadSettings(out ShellSettings settings)
    {
        if (!uint.TryParse(SecondsTextBox.Text, out var seconds))
        {
            settings = ShellSettingsDefaults.Create();
            return false;
        }

        settings = new ShellSettings(
            BrainEndpointTextBox.Text.Trim(),
            seconds,
            PrivateApp: null,
            Provider: SelectedProvider(),
            Model: ModelTextBox.Text.Trim(),
            MicrophoneDeviceId: (MicrophoneComboBox.SelectedItem as MicrophoneDevice)?.Id,
            SpeakReplies: SpeakRepliesCheckBox.IsChecked.GetValueOrDefault(),
            MemoryEnabled: MemoryEnabledCheckBox.IsChecked.GetValueOrDefault(),
            LastOllamaModel: _lastOllamaModel,
            LastChatGPTModel: _lastChatGPTModel,
            Shortcut: _shortcutManager.Shortcut,
            ShortcutAction: ShortcutActionComboBox.SelectedItem as string,
            ActionRatePerMinute: SelectedActionRate());
        return true;
    }

    private uint SelectedActionRate() =>
        ActionSpeedComboBox.SelectedItem is ComboBoxItem { Tag: "120" }
            ? ShellSettingsDefaults.FastActionRate : ShellSettingsDefaults.NormalActionRate;

    private void OnActionSpeedChanged(object sender, SelectionChangedEventArgs e)
    {
        if (!_settingsStore.TrySaveActionRatePreference(SelectedActionRate(), out var diagnostic))
            AppendDiagnostic("Action speed preference: " + diagnostic);
        // A live session has a fixed pacing contract. Use the same scope
        // revocation/reconnect path as other changes to its launch settings.
        if (IsLoaded)
        {
            _voiceRunTimer.Stop();
            DisclosureAcceptedCheckBox.IsChecked = false;
            OnSessionSettingChanged(sender, e);
        }
    }

    private string SelectedProvider() =>
        (ProviderComboBox.SelectedItem as ComboBoxItem)?.Tag as string ?? "local";

    private void SelectProvider(string provider)
    {
        foreach (var item in ProviderComboBox.Items.OfType<ComboBoxItem>())
        {
            if (string.Equals(item.Tag as string, provider, StringComparison.OrdinalIgnoreCase))
            {
                ProviderComboBox.SelectedItem = item;
                return;
            }
        }

        ProviderComboBox.SelectedIndex = 0;
    }

    private void RenderHistory()
    {
        HistoryListBox.Items.Clear();
        foreach (var entry in _historyEntries)
        {
            HistoryListBox.Items.Add(entry.ToString());
        }
    }

    private void OnSaveSettingsClicked(object sender, RoutedEventArgs e)
    {
        if (!TryReadSettings(out var settings))
        {
            SettingsStatusTextBlock.Text = "Duration must be a whole number.";
            AppendDiagnostic("Settings recovery: duration was not saved because it is not a whole number.");
            return;
        }

        if (_settingsStore.TrySave(settings, out var diagnostic))
        {
            SettingsStatusTextBlock.Text = "Saved non-secret settings.";
            AppendDiagnostic(diagnostic);
        }
        else
        {
            SettingsStatusTextBlock.Text = "Not persisted; session continues.";
            AppendDiagnostic("Settings recovery: " + diagnostic);
        }
    }

    private void OnActivityViewChanged(object sender, RoutedEventArgs e)
    {
        if (ActivityListBox is null || HistoryListBox is null || ActivityHelpText is null
            || HistoryHelpText is null || ClearHistoryButton is null || ClearActivityButton is null) return;
        var activity = ActivityViewCheckBox.IsChecked.GetValueOrDefault();
        ActivityListBox.Visibility = ActivityHelpText.Visibility = ClearActivityButton.Visibility =
            activity ? Visibility.Visible : Visibility.Collapsed;
        HistoryListBox.Visibility = HistoryHelpText.Visibility = ClearHistoryButton.Visibility =
            activity ? Visibility.Collapsed : Visibility.Visible;
    }

    private void OnClearActivityClicked(object sender, RoutedEventArgs e) => _activityTimeline.Clear();

    private void OnClearHistoryClicked(object sender, RoutedEventArgs e)
    {
        if (_historyStore.TryClear(out var diagnostic))
        {
            _historyEntries.Clear();
            RenderHistory();
        }

        AppendDiagnostic(diagnostic);
    }

    private void AppendDiagnostic(string message)
    {
        var entry = $"[{DateTime.Now:HH:mm:ss}] {message}{Environment.NewLine}";
        DiagnosticsTextBox.AppendText(entry);
        _diagnosticCharacters += entry.Length;

        // Keep a long-running voice session's presentation log bounded.
        // Trim whole lines and defer one scroll to idle rather than scrolling
        // after every capture, audio or command event.
        if (_diagnosticCharacters > DiagnosticCharacterLimit)
        {
            var existing = DiagnosticsTextBox.Text;
            var keepFrom = Math.Max(0, existing.Length - DiagnosticCharacterLimit / 2);
            var newline = existing.IndexOf('\n', keepFrom);
            DiagnosticsTextBox.Text = newline >= 0 ? existing[(newline + 1)..] : "";
            _diagnosticCharacters = DiagnosticsTextBox.Text.Length;
        }
        if (_diagnosticScrollScheduled) return;
        _diagnosticScrollScheduled = true;
        Dispatcher.BeginInvoke(System.Windows.Threading.DispatcherPriority.Background, () =>
        {
            _diagnosticScrollScheduled = false;
            DiagnosticsTextBox.ScrollToEnd();
        });
    }

    private void OnClosing(object? sender, System.ComponentModel.CancelEventArgs e)
    {
        if (_allowApplicationClose)
        {
            return;
        }

        e.Cancel = true;
        Hide();
    }

    private async void OnShortcutPreferenceChanged(object sender, SelectionChangedEventArgs e)
    {
        if (_refreshingShortcut) return;
        _refreshingShortcut = true;
        ShortcutComboBox.IsEnabled = ShortcutActionComboBox.IsEnabled = false;
        try
        {
            var action = GlobalShortcutManager.NormalizeAction(ShortcutActionComboBox.SelectedItem as string);
            var hold = action == GlobalShortcutManager.HoldAction;
            var shortcutChanged = _shortcutManager.Shortcut != GlobalShortcutManager.NormalizeShortcut(ShortcutComboBox.SelectedItem as string);
            if (_holdMode && (hold != _holdMode || shortcutChanged))
            {
                await CancelHoldAsync();
                if (_audioStreaming || _audioTranscribing)
                    await StopProcessAsync();
            }
            if (!_shortcutManager.Configure(ShortcutComboBox.SelectedItem as string))
            {
                ShortcutComboBox.SelectedItem = _shortcutManager.Shortcut;
                ShortcutActionComboBox.SelectedItem = _holdMode ? GlobalShortcutManager.HoldAction
                    : _settingsStore.Load().Settings.ShortcutAction;
                return;
            }
            if (hold != _holdMode)
            {
                var restart = _alwaysOnVoice.IsRunning;
                _voiceStopping = true;
                _voiceRunTimer.Stop();
                _pendingVoiceText = null;
                ClearVoiceDraft();
                ClearPendingVoiceAudio();
                try
                {
                    if (_audioStreaming || _audioTranscribing)
                        await StopProcessAsync();
                    await _alwaysOnVoice.StopAsync();
                    _holdMode = hold;
                    _shortcutManager.SetHoldMode(hold);
                    _holdReady = false;
                    _holdAcceptInput = false;
                    _voiceStopping = false;
                    if (restart && !_exiting)
                        await StartAlwaysOnVoiceAsync();
                }
                finally { _voiceStopping = false; }
            }
            if (!_settingsStore.TrySaveShortcutPreference(_shortcutManager.Shortcut, action, out var diagnostic))
                AppendDiagnostic("Shortcut preference: " + diagnostic);
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Voice shortcut change failed: " + ex.GetType().Name);
            TalkStatusTextBlock.Text = "Voice mode needs attention; press Mute and Listen to retry.";
        }
        finally
        {
            _refreshingShortcut = false;
            ShortcutComboBox.IsEnabled = ShortcutActionComboBox.IsEnabled = true;
        }
    }

    private async Task CancelHoldAsync()
    {
        if (!_holdMode) return;
        var hadInput = _holdAcceptInput || _shortcutManager.IsHolding;
        _holdAcceptInput = false;
        _shortcutManager.CancelHold();
        if (!hadInput) return;
        _holdReady = false;
        _voiceRunTimer.Stop();
        _pendingVoiceText = null;
        ClearVoiceDraft();
        ClearPendingVoiceAudio();
        try { await _alwaysOnVoice.SetHoldingAsync(false, cancel: true); }
        catch (Exception ex)
        {
            AppendDiagnostic("Hold-to-talk cancellation: " + ex.GetType().Name);
            await _alwaysOnVoice.StopAsync();
        }
    }

    private async Task BeginHoldAsync()
    {
        if (!_holdMode || !_holdReady || !_shortcutManager.IsHolding || !_alwaysOnVoice.IsRunning
            || _voiceStopping || _exiting || _closingSession || _stopTask is not null || _refreshingShortcut)
        {
            _shortcutManager.CancelHold();
            return;
        }
        if (_suppressReplyAudio)
        {
            // The explicit chord interrupts speech, but do not record playback.
            InterruptReplySpeech();
            _shortcutManager.CancelHold();
            TalkStatusTextBlock.Text = "Reply interrupted. Release and hold again to talk.";
            return;
        }
        if (_holdStreaming != CanStreamAudio)
        {
            _shortcutManager.CancelHold();
            await UpdateVoiceStreamingAsync();
            return;
        }
        _discardPlaybackUtterance = false;
        _holdReady = false;
        _holdAcceptInput = true;
        _voiceRunTimer.Stop();
        StopButton.IsEnabled = true;
        TalkStatusTextBlock.Text = "Hold to speak; release to submit.";
        try { await _alwaysOnVoice.SetHoldingAsync(true); }
        catch (Exception ex)
        {
            AppendDiagnostic("Hold-to-talk start failed: " + ex.GetType().Name);
            await CancelHoldAsync();
        }
    }

    private async void OnHoldReleased(object? sender, EventArgs e)
    {
        if (!_holdMode || !_holdAcceptInput) return;
        try
        {
            await _alwaysOnVoice.SetHoldingAsync(false);
            TalkStatusTextBlock.Text = "Hold released; processing your request.";
        }
        catch (Exception ex)
        {
            AppendDiagnostic("Hold-to-talk release failed: " + ex.GetType().Name);
            await CancelHoldAsync();
            if (_audioStreaming || _audioTranscribing) await StopProcessAsync();
        }
    }

    private async void OnGlobalShortcutActivated(object? sender, EventArgs e)
    {
        switch (GlobalShortcutManager.NormalizeAction(ShortcutActionComboBox.SelectedItem as string))
        {
            case GlobalShortcutManager.HoldAction:
                await BeginHoldAsync();
                return;
            case GlobalShortcutManager.VoiceAction:
                await ToggleMicrophoneAsync();
                return;
            case GlobalShortcutManager.StopAction:
                await StopFromTrayAsync();
                return;
        }
        Show();
        WindowState = WindowState.Normal;
        Activate();
        TaskTextBox.Focus();
        LiveStatusTextBlock.Text = _processController.IsRunning
            ? "Live: shortcut received; current run remains active."
            : "Live: shortcut received; enter a task, review disclosure, then Run.";
        AppendDiagnostic("Global shortcut " + _shortcutManager.Shortcut + " received; focus returned to the task field.");
    }

    private void OnGlobalShortcutRegistrationFailed(object? sender, string diagnostic)
    {
        ShortcutStatusTextBlock.Text = diagnostic;
        AppendDiagnostic("Global shortcut: " + diagnostic);
    }

    private void OnGlobalShortcutRegistered(object? sender, EventArgs e)
    {
        ShortcutStatusTextBlock.Text = _shortcutManager.Shortcut == GlobalShortcutManager.DisabledShortcut
            ? "Global shortcut disabled." : _shortcutManager.Shortcut + " registered.";
        AppendDiagnostic(ShortcutStatusTextBlock.Text);
    }
    private static class StructuredEventParser
    {
        private const int SupportedVersion = 1;

        public static bool LooksLikeEnvelope(string text) =>
            text.TrimStart().StartsWith("{", StringComparison.Ordinal);

        public static bool TryParse(string text, out FreefallUiEvent? result)
        {
            result = null;
            if (!LooksLikeEnvelope(text))
            {
                return false;
            }

            try
            {
                using var document = JsonDocument.Parse(text);
                var root = document.RootElement;
                if (root.ValueKind != JsonValueKind.Object
                    || !TryGetInt32(root, "version", out var version)
                    || version != SupportedVersion
                    || !TryGetUInt64(root, "sequence", out _)
                    || !root.TryGetProperty("event", out var eventElement)
                    || eventElement.ValueKind != JsonValueKind.Object
                    || !TryGetString(eventElement, "type", out var type))
                {
                    return false;
                }

                result = type switch
                {
                    "connection" => ParseConnection(eventElement),
                "privacy" => new FreefallUiEvent.PrivacyDisclosure(
                        $"Session provider: {SafeToken(GetOptionalString(eventElement, "provider") ?? "unknown")}; " +
                        $"decider: {SafeToken(GetOptionalString(eventElement, "decider") ?? "unknown")}; " +
                        $"STT: {SafeToken(GetOptionalString(eventElement, "stt") ?? "unknown")}.",
                        eventElement.TryGetProperty("voice_local", out var voiceLocal) && voiceLocal.ValueKind == JsonValueKind.True,
                        GetOptionalString(eventElement, "provider"), GetOptionalString(eventElement, "decider")),
                    "task" => ParseTask(eventElement),
                    "companion" => CompanionMark.TryParse(eventElement, out var mark)
                        ? new FreefallUiEvent.CompanionDrawing(mark!) : null,
                    "safety" => ParseSafety(eventElement),
                    "diagnostic" => ParseDiagnostic(eventElement),
                    "lifecycle" => ParseLifecycle(eventElement),
                    _ => null
                };
                return result is not null;
            }
            catch (JsonException)
            {
                return false;
            }
            catch (InvalidOperationException)
            {
                return false;
            }
        }

        private static FreefallUiEvent ParseConnection(JsonElement value)
        {
            if (!TryGetString(value, "state", out var state))
            {
                return new FreefallUiEvent.Diagnostic(
                    "Structured connection event omitted its state.",
                    FreefallEventSeverity.Warning,
                    "session",
                    "event_missing_state");
            }

            return state.ToLowerInvariant() switch
            {
                "connected" => new FreefallUiEvent.ConnectionEstablished(
                    SafeToken(GetOptionalString(value, "session") ?? "unknown"),
                    "local brain"),
                "connecting" => new FreefallUiEvent.ConnectionInfo("Connecting to the configured brain."),
                "disconnected" => new FreefallUiEvent.ConnectionInfo("Brain connection closed."),
                "failed" => new FreefallUiEvent.Diagnostic(
                    "The brain connection failed.",
                    FreefallEventSeverity.Error,
                    "brain",
                    "connection_failed"),
                _ => new FreefallUiEvent.Diagnostic(
                    "The client reported an unknown connection state.",
                    FreefallEventSeverity.Warning,
                    "session",
                    "unknown_connection_state")
            };
        }

        private static FreefallUiEvent ParseTask(JsonElement value)
        {
            var kind = GetOptionalString(value, "kind")?.ToLowerInvariant();
            return kind switch
            {
                "updated" => new FreefallUiEvent.TaskUpdate(
                    GetOptionalString(value, "task_id") ?? "", SafeState(GetOptionalString(value, "state")),
                    GetOptionalString(value, "title") ?? "", GetOptionalString(value, "origin")),
                "label" => new FreefallUiEvent.CompanionLabel(
                    GetOptionalString(value, "label") ?? "", GetOptionalString(value, "detail")),
                "plan-ready" => new FreefallUiEvent.TaskProgress(
                    $"Task plan ready ({SafeCount(value, "command_count")} command(s))."),
                "message" => new FreefallUiEvent.Reply(
                    GetOptionalString(value, "text") ?? ""),
                _ => new FreefallUiEvent.Diagnostic(
                    "The client reported an unknown task event.",
                    FreefallEventSeverity.Warning,
                    "session",
                    "unknown_task_event")
            };
        }

        private static FreefallUiEvent ParseSafety(JsonElement value)
        {
            var kind = GetOptionalString(value, "kind")?.ToLowerInvariant();
            return kind switch
            {
                "confirmation-requested" => ParseConfirmation(value),
                "confirmation-resolved" => new FreefallUiEvent.ConfirmationResolved(
                    GetOptionalString(value, "confirm_id") ?? ""),
                "protocol" => new FreefallUiEvent.SafetyNotice(
                    "The client reported a safety protocol event.",
                    FreefallEventSeverity.Info),
                _ => new FreefallUiEvent.Diagnostic(
                    "The client reported an unknown safety event.",
                    FreefallEventSeverity.Warning,
                    "safety",
                    "unknown_safety_event")
            };
        }

        private static FreefallUiEvent ParseConfirmation(JsonElement value)
        {
            var id = GetOptionalString(value, "confirm_id");
            var countdownValid = value.TryGetProperty("countdown_s", out var countdownValue)
                && countdownValue.ValueKind == JsonValueKind.Number
                && countdownValue.TryGetDouble(out var seconds) && double.IsFinite(seconds);
            if (string.IsNullOrEmpty(id) || id.Length > 128 || id.Any(char.IsControl) || !countdownValid)
                return new FreefallUiEvent.Diagnostic("Invalid safety confirmation.", FreefallEventSeverity.Error, "safety");
            return new FreefallUiEvent.ConfirmationRequested(
                id, SafeText(GetOptionalString(value, "summary")), countdownValue.GetDouble());
        }

        private static FreefallUiEvent ParseDiagnostic(JsonElement value)
        {
            var rawCode = GetOptionalString(value, "code");
            var rawMessage = GetOptionalString(value, "message") ?? "";
            if (rawCode == "command_result")
            {
                var parts = rawMessage.Split(' ');
                if ((parts.Length is 2 or 3) && (parts[^1] is "ok=true" or "ok=false"))
                {
                    var observation = parts.Length == 3 ? parts[1] switch
                    {
                        "outcome=simulation" => CommandObservation.Simulation,
                        "outcome=readback" => CommandObservation.Readback,
                        "outcome=selection" => CommandObservation.Selection,
                        "outcome=non-input" => CommandObservation.NonInput,
                        _ => CommandObservation.Acknowledgement
                    } : CommandObservation.Acknowledgement;
                    return new FreefallUiEvent.CommandAcknowledgement(parts[^1] == "ok=true", observation);
                }
            }
            if (rawCode is "audio_onset_frame" or "capture")
            {
                var parts = rawMessage.Split(' ');
                if (parts.Length == 2 && (parts[0] is "frame=true" or "frame=false")
                    && parts[1].StartsWith("duration_ms=", StringComparison.Ordinal)
                    && uint.TryParse(parts[1][12..], out var duration))
                    return rawCode == "audio_onset_frame"
                        ? new FreefallUiEvent.OnsetCapture(parts[0] == "frame=true", duration)
                        : new FreefallUiEvent.CaptureState(parts[0] == "frame=true", duration);
            }
            var code = SafeText(rawCode);
            var message = SafeText(GetOptionalString(value, "message"));
            var severity = (code + " " + message).Contains("error", StringComparison.OrdinalIgnoreCase)
                || (code + " " + message).Contains("fail", StringComparison.OrdinalIgnoreCase)
                ? FreefallEventSeverity.Error
                : FreefallEventSeverity.Warning;
            return new FreefallUiEvent.Diagnostic(message, severity, "client", code);
        }

        private static FreefallUiEvent ParseLifecycle(JsonElement value)
        {
            var state = SafeState(GetOptionalString(value, "state"));
            var detail = GetOptionalString(value, "detail");
            if (state == "running" && detail == "ready")
                return new FreefallUiEvent.SessionReady();
            if (state == "running" && detail == "audio task submitted")
                return new FreefallUiEvent.AudioTaskSubmitted();
            if (state == "running" && detail == "steering submitted")
                return new FreefallUiEvent.SteeringSubmitted();
            if (state is "finished" or "failed" or "stopped")
                return new FreefallUiEvent.TaskLifecycle(state);
            var summary = detail is null
                ? $"Client lifecycle: {state}."
                : $"Client lifecycle: {state} ({SafeText(detail)}).";
            return new FreefallUiEvent.Lifecycle(summary);
        }

        private static string SafeText(string? value) =>
            SecretRedactor.RedactTaskPreview(value);

        private static string SafeToken(string value)
        {
            var token = SecretRedactor.RedactTaskPreview(value);
            return token.Length <= 80 ? token : token[..80] + "...";
        }

        private static string SafeState(string? value)
        {
            var state = value?.Trim().ToLowerInvariant();
            return state is "queued" or "active" or "done" or "stopped"
                or "starting" or "running" or "stopping" or "finished" or "failed"
                ? state
                : "updated";
        }

        private static string SafeCount(JsonElement value, string propertyName) =>
            value.TryGetProperty(propertyName, out var count)
                && count.ValueKind == JsonValueKind.Number
                && count.TryGetUInt64(out var number)
                && number <= 10_000
                ? number.ToString(System.Globalization.CultureInfo.InvariantCulture)
                : "unknown number of";

        private static string? GetOptionalString(JsonElement value, string propertyName) =>
            value.TryGetProperty(propertyName, out var property)
                && property.ValueKind == JsonValueKind.String
                ? property.GetString()
                : null;

        private static bool TryGetString(JsonElement value, string propertyName, out string text)
        {
            text = GetOptionalString(value, propertyName) ?? string.Empty;
            return text.Length > 0;
        }

        private static bool TryGetInt32(JsonElement value, string propertyName, out int number)
        {
            number = 0;
            return value.TryGetProperty(propertyName, out var property)
                && property.ValueKind == JsonValueKind.Number
                && property.TryGetInt32(out number);
        }

        private static bool TryGetUInt64(JsonElement value, string propertyName, out ulong number)
        {
            number = 0;
            return value.TryGetProperty(propertyName, out var property)
                && property.ValueKind == JsonValueKind.Number
                && property.TryGetUInt64(out number);
        }
    }
}

