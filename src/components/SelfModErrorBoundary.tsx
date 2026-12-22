import React from 'react';
import { CircleAlert, Copy, Inspect, RotateCw, Wrench } from 'kubai-icons-react/line';
import { pushFrontendError } from '../lib/frontendErrorStore';
import { ipc } from '../lib/ipc';
import '../styles/self-debug.css';

interface SelfModErrorBoundaryProps {
  children: React.ReactNode;
}

interface SelfModErrorBoundaryState {
  hasError: boolean;
  errorMessage: string;
  errorStack: string;
  componentStack: string;
  copied: boolean;
}

/**
 * Self-bootstrap safety net preventing a white-screen lockout when live-editing
 * Keel's own frontend during self-modification.
 */
export class SelfModErrorBoundary extends React.Component<
  SelfModErrorBoundaryProps,
  SelfModErrorBoundaryState
> {
  constructor(props: SelfModErrorBoundaryProps) {
    super(props);
    this.state = {
      hasError: false,
      errorMessage: '',
      errorStack: '',
      componentStack: '',
      copied: false,
    };
  }

  static getDerivedStateFromError(error: Error): Partial<SelfModErrorBoundaryState> {
    return {
      hasError: true,
      errorMessage: error?.message || String(error),
      errorStack: error?.stack || '',
    };
  }

  componentDidCatch(error: Error, info: React.ErrorInfo): void {
    const compStack = info?.componentStack || '';
    this.setState({ componentStack: compStack });
    pushFrontendError(
      'boundary',
      error?.message || String(error),
      [error?.stack, compStack].filter(Boolean).join('\n'),
    );
  }

  private handleRetry = () => {
    this.setState({
      hasError: false,
      errorMessage: '',
      errorStack: '',
      componentStack: '',
      copied: false,
    });
  };

  private handleReload = () => {
    window.location.reload();
  };

  private handleCopy = () => {
    const { errorMessage, errorStack, componentStack } = this.state;
    const report = [
      'Keel 前端渲染异常（已由防白屏安全网拦截）：',
      `错误：${errorMessage}`,
      errorStack ? `\n堆栈：\n${errorStack}` : '',
      componentStack ? `\n组件栈：${componentStack}` : '',
      '\n请定位并修复此问题。',
    ]
      .filter(Boolean)
      .join('\n');
    navigator.clipboard?.writeText(report).catch(() => {});
    this.setState({ copied: true });
    window.setTimeout(() => this.setState({ copied: false }), 1800);
  };

  private handleDevtools = () => {
    void ipc.toggleDevtools().catch(() => {});
  };

  render(): React.ReactNode {
    if (!this.state.hasError) {
      return this.props.children;
    }

    const { errorMessage, errorStack, componentStack, copied } = this.state;

    return (
      <div className="selfmod-crash-shell" role="alert">
        <div className="selfmod-crash-card">
          <div className="selfmod-crash-head">
            <span className="selfmod-crash-icon">
              <CircleAlert size={18} strokeWidth={1.6} color="var(--danger-ink)" trigger="none" />
            </span>
            <div className="selfmod-crash-titles">
              <h1>界面渲染已由安全网拦截</h1>
              <p>自举改造产生前端异常，对话与本地数据不受影响。修复代码后点击重试即可恢复。</p>
            </div>
          </div>

          <div className="selfmod-crash-msg mono">{errorMessage || '未知渲染错误'}</div>

          {(errorStack || componentStack) && (
            <details className="selfmod-crash-details">
              <summary>查看完整错误堆栈</summary>
              <pre className="selfmod-crash-pre mono">
                {[errorStack, componentStack].filter(Boolean).join('\n\n')}
              </pre>
            </details>
          )}

          <div className="selfmod-crash-actions">
            <button type="button" className="btn primary sm" onClick={this.handleRetry}>
              <Wrench size={13} strokeWidth={1.6} trigger="none" />
              <span>重试渲染</span>
            </button>
            <button type="button" className="btn secondary sm" onClick={this.handleReload}>
              <RotateCw size={13} strokeWidth={1.6} trigger="none" />
              <span>刷新界面</span>
            </button>
            <button type="button" className="btn ghost sm" onClick={this.handleCopy}>
              <Copy size={13} strokeWidth={1.6} trigger="none" />
              <span>{copied ? '已复制报错' : '复制报错给智能体'}</span>
            </button>
            <button type="button" className="btn ghost sm" onClick={this.handleDevtools}>
              <Inspect size={13} strokeWidth={1.6} trigger="none" />
              <span>DevTools</span>
            </button>
          </div>
        </div>
      </div>
    );
  }
}
