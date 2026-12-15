// Included inside the extractor's anonymous namespace. Inventory mode walks
// declarations, including constructors and alias templates missing from the
// callable ABI schema. It never infers an ownership policy from a type name.
class PublicInventory final : public MatchFinder::MatchCallback {
 public:
  void run(const MatchFinder::MatchResult& match) override {
    const auto* decl = match.Nodes.getNodeAs<clang::NamedDecl>("api");
    if (!decl || decl->isImplicit() || decl->getDeclName().isEmpty() ||
        !has_public_access(*decl) || decl->isInAnonymousNamespace()) return;
    for (auto* parent = decl->getDeclContext(); parent; parent = parent->getParent()) {
      if (parent->isFunctionOrMethod() ||
          !has_public_access(*Decl::castFromDeclContext(parent))) return;
    }
    const auto& sm = *match.SourceManager;
    const auto location = sm.getExpansionLoc(decl->getLocation());
    if (location.isInvalid()) return;
    const auto file = canonical_path(sm.getFilename(location));
    if (file.compare(0, root_.size(), root_) != 0) return;
    const auto qualified = decl->getQualifiedNameAsString();
    if (qualified.rfind(Namespace + "::", 0) != 0) return;
    const auto* fn = llvm::dyn_cast<FunctionDecl>(decl);
    std::string kind;
    if (fn) {
      if (fn->isDeleted() || fn->getFriendObjectKind() != Decl::FOK_None) return;
      if (llvm::isa<clang::CXXConstructorDecl>(fn)) kind = "constructor";
      else if (llvm::isa<clang::CXXDestructorDecl>(fn)) kind = "destructor";
      else if (llvm::isa<CXXMethodDecl>(fn)) kind = "method";
      else kind = "function";
    } else if (const auto* record = llvm::dyn_cast<CXXRecordDecl>(decl)) {
      if (!record->isThisDeclarationADefinition() || record->isLambda()) return;
      kind = "record";
    } else if (llvm::isa<clang::TypedefNameDecl>(decl)) kind = "alias";
    else if (llvm::isa<clang::EnumDecl>(decl)) kind = "enum";
    else if (llvm::isa<clang::EnumConstantDecl>(decl)) kind = "enumerator";
    else if (llvm::isa<clang::FieldDecl>(decl)) kind = "field";
    else if (const auto* var = llvm::dyn_cast<clang::VarDecl>(decl)) {
      if (llvm::isa<ParmVarDecl>(var) || llvm::isa<clang::NonTypeTemplateParmDecl>(var)) return;
      kind = "variable";
    } else return;
    llvm::SmallString<128> usr;
    if (clang::index::generateUSRForDecl(decl, usr)) {
      llvm::errs() << "cannot identify public declaration " << qualified << "\n";
      failed_ = true;
      return;
    }
    const std::string id = usr.str().str();
    llvm::json::Object row;
    row["id"] = id;
    row["kind"] = kind;
    row["name"] = qualified;
    row["header"] = file.substr(root_.size());
    row["line"] = static_cast<int64_t>(sm.getExpansionLineNumber(location));
    if (fn) row["signature"] = fn->getType().getAsString();
    if (const auto* alias = llvm::dyn_cast<clang::TypedefNameDecl>(decl))
      row["underlying"] = alias->getUnderlyingType().getAsString();
    if (decl->getDescribedTemplate()) row["template"] = true;
    entries_.emplace(id, std::move(row));
  }

  int write() const {
    if (failed_ || entries_.empty()) {
      llvm::errs() << "public declaration inventory is incomplete or empty\n";
      return 1;
    }
    std::error_code error;
    llvm::raw_fd_ostream output(OutputPath, error);
    if (error) { llvm::errs() << error.message() << "\n"; return 1; }
    output << "{\"schema\":\"terlan.cpp.inventory.v1\",\"declarations\":[\n";
    bool first = true;
    for (const auto& entry : entries_) {
      if (!first) output << ",\n";
      first = false;
      output << llvm::formatv("{0}", llvm::json::Value(llvm::json::Object(entry.second)));
    }
    output << "\n]}\n";
    output.close();
    return output.has_error() ? 1 : 0;
  }

 private:
  const std::string root_ = canonical_path(HeaderRoot) + "/";
  bool failed_ = false;
  std::map<std::string, llvm::json::Object> entries_;
};
