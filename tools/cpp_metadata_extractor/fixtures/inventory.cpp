namespace api_fixture {
template<class T> class Holder {
 public:
  explicit Holder(T);
  T value() const;
  T value(int) const;
  using Element = T;
 private:
  struct Hidden { int leak(); };
  T secret;
};
using IntHolder = Holder<int>;
inline int inspect(IntHolder& h) {
  int local = h.value();
  return local;
}
}
namespace other { struct Excluded {}; }
