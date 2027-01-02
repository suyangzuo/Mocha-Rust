(() => {
  if (window.__mochaBridgeInstalled) return;
  window.__mochaBridgeInstalled = true;

  const rawInvoke = (command, args = {}) => {
    if (window.__TAURI__?.core?.invoke) return window.__TAURI__.core.invoke(command, args);
    if (window.__TAURI_INTERNALS__?.invoke) return window.__TAURI_INTERNALS__.invoke(command, args);
    return Promise.reject(new Error('Tauri IPC 尚未就绪'));
  };

  const invoke = (command, args = {}) => Promise.resolve(rawInvoke(command, args)).catch((error) => {
    if (error instanceof Error) throw error;
    const message = typeof error === 'string' ? error : (error?.message || String(error));
    throw new Error(message);
  });

  const listen = (eventName, callback) => {
    let unlisten = null;
    const attach = () => {
      const eventApi = window.__TAURI__?.event;
      if (!eventApi?.listen) {
        setTimeout(attach, 10);
        return;
      }
      Promise.resolve(eventApi.listen(eventName, (event) => callback(event.payload)))
        .then((fn) => { unlisten = fn; })
        .catch((error) => console.error('[Mocha bridge] 事件监听失败：' + eventName, error));
    };
    attach();
    return () => {
      if (typeof unlisten === 'function') unlisten();
    };
  };

  window.desktop = {
    window: (action) => { invoke('window_control', { action }).catch(() => {}); },
  };

  window.addEventListener('keydown', (event) => {
    if (event.key === 'F12') {
      event.preventDefault();
      invoke('toggle_devtools').catch(() => {});
    }
  }, true);

  if (window.__MOCHA_MODE__ === 'server') {
    window.serverApi = {
      dashboard: () => invoke('server_dashboard'),
      internetStatus: () => invoke('server_internet_status'),
      startupState: () => invoke('server_startup_state'),
      restoreExam: () => invoke('server_restore_exam'),
      deletePaper: () => invoke('server_delete_paper'),
      deleteStudent: (clientId) => invoke('server_delete_student', { clientId }),
      updateStudentProfile: (clientId, field, value) => invoke('server_update_student_profile', { clientId, field, value }),
      importPaper: () => invoke('server_import_paper'),
      exportGrades: () => invoke('server_export_grades'),
      resetExam: () => invoke('server_reset_exam'),
      onUpdated: (callback) => listen('server:updated', callback),
      onInternetStatus: (callback) => listen('server:internet-status', callback),
      onLoginRejected: (callback) => listen('server:login-rejected', callback),
    };
  } else {
    window.examApi = {
      connection: () => invoke('client_connection'),
      paper: () => invoke('client_paper'),
      login: (student) => invoke('client_login', { value: student }),
      submissionStatus: (student) => invoke('client_submission_status', { value: student }),
      identityCheck: (student) => invoke('client_identity_check', { value: student }),
      progress: (progress) => invoke('client_progress', { value: progress }),
      submit: (answers) => invoke('client_submit', { answers }),
      logout: () => invoke('client_logout'),
      exit: () => invoke('client_exit'),
      onConnection: (callback) => listen('client:connection', callback),
      onExamReset: (callback) => listen('client:exam-reset', callback),
      onForceLogout: (callback) => listen('client:force-logout', callback),
      onStudentUpdated: (callback) => listen('client:student-updated', callback),
      onSubmitted: (callback) => listen('client:submitted', callback),
      onCloseRequested: (callback) => listen('client:close-requested', callback),
    };
  }
})();
