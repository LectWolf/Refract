import { Component, type ReactNode } from 'react';

export class ConsoleErrorBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div role="alert" className="mx-auto my-10 max-w-md rounded-2xl border border-neutral-200 bg-white p-6 text-center dark:border-white/10 dark:bg-[#18181b]">
        <h2 className="text-base font-semibold">页面加载失败</h2>
        <p className="mt-2 text-sm text-neutral-500 dark:text-neutral-400">刷新后重新加载页面资源。</p>
        <button type="button" className="btn-primary mt-4 h-9 px-4 text-sm" onClick={() => window.location.reload()}>刷新页面</button>
      </div>
    );
  }
}
