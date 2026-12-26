export function RequestDraftHeading() {
  return (
    <div className="mt-6 mb-4">
      <h2 className="text-lg font-semibold">Your draft</h2>
      <p role="status" className="text-warning mt-1 text-sm">
        Unsaved changes
      </p>
      <p className="mt-1 text-sm">You can save these terms as a template.</p>
    </div>
  );
}
