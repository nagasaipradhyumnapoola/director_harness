import { Component, type ReactNode } from "react";
import { Button } from "@/components/ui/button";

/** Keeps a fault in one part of the window from taking the rest with it:
 *  the agents beside it go on being seen. */
export class Guard extends Component<{ what: string; children: ReactNode }, { fault: Error | null }> {
  state: { fault: Error | null } = { fault: null };

  static getDerivedStateFromError(fault: Error) {
    return { fault };
  }

  render() {
    const { fault } = this.state;
    if (!fault) return this.props.children;
    return (
      <div
        role="alert"
        className="flex h-full flex-col items-center justify-center gap-2 overflow-hidden rounded-[12px] border border-line bg-surface-1 p-4 text-center"
      >
        <div className="text-text-1">{this.props.what} could not be shown</div>
        <p className="line-clamp-3 max-w-md text-[12px] text-text-3">
          {fault.message}. What works there goes on working.
        </p>
        <Button size="sm" onClick={() => this.setState({ fault: null })}>
          Show it again
        </Button>
      </div>
    );
  }
}
