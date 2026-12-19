use svgtypes::PathSegment;

/// A path segment convertible to and from the SVG representation used by the generator.
pub trait SvgPathSegment: Copy {
    #[doc(hidden)]
    fn into_current(self) -> PathSegment;

    #[doc(hidden)]
    fn from_current(segment: PathSegment) -> Self;
}

impl SvgPathSegment for PathSegment {
    fn into_current(self) -> PathSegment {
        self
    }

    fn from_current(segment: PathSegment) -> Self {
        segment
    }
}
